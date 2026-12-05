from bisect import bisect_left
from collections.abc import Iterator
from operator import attrgetter
from pathlib import Path

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of

CHECK_ID, EXPORT_LIST, PACKAGE_INIT, SCRIPT_INDEX_STEM = "DEP-4", "__all__", "__init__.py", "index"
EXPORT_LIST_LEN, STRING_CHILD_COUNT, _START = len(EXPORT_LIST), 3, attrgetter("start_byte")
DYNAMIC_NAMESPACE_MARKERS = ("globals()", "sys.modules[", "def __getattr__", "lazy.attach")
IMPORT_KINDS = frozenset(["import_from_statement", "import_statement", "future_import_statement"])
LEFT_ASSIGN_KINDS, LEFT_OTHER_KINDS = ("assignment", "augmented_assignment"), ("for_statement", "type_alias_statement")
SINGLE_FIELDS = tuple((k, "name") for k in ("class_definition", "function_definition", "named_expression")) + tuple(
    (k, "left") for k in (*LEFT_ASSIGN_KINDS, *LEFT_OTHER_KINDS)
)
MULTI_FIELDS = (("import_from_statement", "name"), ("import_statement", "name"))
BINDING_KINDS, EXPORT_SEQUENCE_KINDS = ("as_pattern_target", "global_statement"), frozenset({"list", "tuple"})
STAR_EXPORT_EXCLUSIONS, SCRIPT_LANGUAGE_SET = (
    frozenset({"export_clause", "namespace_export"}),
    frozenset(SCRIPT_LANGUAGES),
)
SUMMARY = (
    "Python: a package __init__.py that re-exports names without __all__, and __all__ entries that are "
    "undefined or private. JS/TS: export * from a relative module in an index file. Tests are exempt."
)


def _discard_target(parsed: ParsedFile, target: Node, missing: set[str]) -> None:
    kind = target.type
    if kind == "identifier" or (kind == "dotted_name" and target.named_child_count == 1):
        val = parsed.text[target.start_byte : target.end_byte] if parsed.is_ascii else (parsed.text_of(target) or "")
        missing.discard(val)
        return
    if kind == "aliased_import":
        parts = [target.child_by_field_name("name"), target.child_by_field_name("alias")]
        [_discard_target(parsed, part, missing) for part in parts if part is not None]
        return
    to = parsed.text_of
    missing.difference_update(to(c) or "" for c in all_nodes(target) if c.type == "identifier")


def _top_level_targets(stmt: Node) -> list[Node]:
    node = stmt.child_by_field_name("definition") if stmt.type == "decorated_definition" else stmt
    if node is None:
        return []
    kind = node.type
    if kind in ("class_definition", "function_definition"):
        return [] if (t := node.child_by_field_name("name")) is None else [t]
    if kind in ("import_from_statement", "import_statement"):
        return node.children_by_field_name("name")
    if kind == "expression_statement":
        c = node.named_child(0) if node.named_child_count else None
        return [t] if c is not None and c.type in LEFT_ASSIGN_KINDS and (t := c.child_by_field_name("left")) else []
    return [t] if kind == "type_alias_statement" and (t := node.child_by_field_name("left")) is not None else []


def _missing_defined_names(parsed: ParsedFile, needed: set[str]) -> set[str]:
    missing, is_ascii, text = set(needed), parsed.is_ascii, parsed.text
    for stmt in parsed.root.named_children:
        for t in _top_level_targets(stmt):
            simple = is_ascii and (t.type == "identifier" or (t.type == "dotted_name" and t.named_child_count == 1))
            missing.discard(text[t.start_byte : t.end_byte]) if simple else _discard_target(parsed, t, missing)
        if not missing:
            return missing
    bt = parsed.nodes_by_type
    targets = [t for k, f in MULTI_FIELDS for n in bt.get(k, ()) for t in n.children_by_field_name(f)]
    targets += [t for k, f in SINGLE_FIELDS for n in bt.get(k, ()) if (t := n.child_by_field_name(f))]
    targets += [n for k in BINDING_KINDS for n in bt.get(k, ())]
    for target in targets:
        _discard_target(parsed, target, missing)
        if not missing:
            break
    return missing


def _export_nodes_at(nodes: list[Node], positions: list[int], parsed: ParsedFile) -> list[Node]:
    to, found = parsed.text_of, list[Node]()
    for pos in positions:
        idx = bisect_left(nodes, pos, key=_START)
        while idx < len(nodes) and nodes[idx].start_byte == pos:
            found.append(nodes[idx]) if to(nodes[idx].child_by_field_name("left")) == EXPORT_LIST else None
            idx += 1
    return found


def _find_export_nodes(parsed: ParsedFile) -> list[Node]:
    bt, text, to = parsed.nodes_by_type, parsed.text, parsed.text_of
    if parsed.is_ascii:
        pos, ps = text.find(EXPORT_LIST), list[int]()
        while pos != -1:
            ps.append(pos)
            pos = text.find(EXPORT_LIST, pos + EXPORT_LIST_LEN)
        matched = [
            n for k in LEFT_ASSIGN_KINDS if (ns := bt.get(k)) is not None for n in _export_nodes_at(ns, ps, parsed)
        ]
    else:
        matched = [
            n for k in LEFT_ASSIGN_KINDS for n in bt.get(k, ()) if to(n.child_by_field_name("left")) == EXPORT_LIST
        ]
    matched += [n for k in LEFT_OTHER_KINDS for n in bt.get(k, ()) if to(n.child_by_field_name("left")) == EXPORT_LIST]
    return sorted(matched, key=_START) if len(matched) > 1 else matched


def _plain_string_text(parsed: ParsedFile, entry: Node) -> str | None:
    if entry.child_count != STRING_CHILD_COUNT:
        return None
    p0, p1, p2 = entry.child(0), entry.child(1), entry.child(2)
    types = (None if p0 is None else p0.type, None if p1 is None else p1.type, None if p2 is None else p2.type)
    if p1 is None or types != ("string_start", "string_content", "string_end"):
        return None
    return parsed.text[p1.start_byte : p1.end_byte] if parsed.is_ascii else (parsed.text_of(p1) or "")


def export_list_findings(parsed: ParsedFile, entries: list[tuple[Node, str]]) -> Iterator[Finding]:
    if not entries:
        return
    is_open = "wildcard_import" in parsed.nodes_by_type
    missing = set[str]() if is_open else _missing_defined_names(parsed, {name for _, name in entries})
    if missing and any(marker in parsed.text for marker in DYNAMIC_NAMESPACE_MARKERS):
        missing = set()
    for entry, name in entries:
        if name in missing:
            msg = f"{EXPORT_LIST} lists '{name}', which the module neither defines nor imports; remove or fix it"
            yield Finding(parsed.path, line_of(entry), CHECK_ID, Severity.ERROR, msg)
        elif name.startswith("_") and not name.endswith("__"):
            msg = f"{EXPORT_LIST} lists the private name '{name}'; drop it or make it public deliberately"
            yield Finding(parsed.path, line_of(entry), CHECK_ID, Severity.WARNING, msg)


def _imports_from_submodule(parsed: ParsedFile, stmt: Node, package: Path) -> bool:
    if stmt.type != "import_from_statement" or (src := stmt.child_by_field_name("module_name")) is None:
        return False
    if src.type == "relative_import":
        return any(c.type == "dotted_name" for c in src.named_children)
    parts = (parsed.text_of(src) or "").split(".")
    return parts[0] in package.parts and parts[-1] != package.name


def package_reexport_findings(parsed: ParsedFile, *, has_entries: bool) -> Iterator[Finding]:
    if has_entries or (EXPORT_LIST in parsed.text and not _missing_defined_names(parsed, {EXPORT_LIST})):
        return
    stmts, pkg, to = parsed.root.named_children, Path(parsed.path).absolute().parent, parsed.text_of
    if not (subs := [s for s in stmts if _imports_from_submodule(parsed, s, pkg)]):
        return
    used = {to(c) or "" for n in stmts if n.type not in IMPORT_KINDS for c in all_nodes(n) if c.type == "identifier"}
    for stmt in subs:
        names = [
            b or ""
            for imp in stmt.children_by_field_name("name")
            if (o := to(imp.child_by_field_name("name")) or to(imp)) is not None
            and ((b := to(imp.child_by_field_name("alias")) or o) != o or imp.type != "aliased_import")
            and (b or "") not in used
        ]
        names.extend("*" for c in stmt.named_children if c.type == "wildcard_import")
        if names:
            msg = f"package re-exports {', '.join(names)} without {EXPORT_LIST}; declare the public names in it"
            yield Finding(parsed.path, line_of(stmt), CHECK_ID, Severity.WARNING, msg)
            return


def script_findings(parsed: ParsedFile) -> list[Finding]:
    if "*" not in parsed.text or "export_statement" not in parsed.nodes_by_type or parsed.is_test:
        return []
    out: list[Finding] = []
    for s in parsed.root.named_children:
        if s.type != "export_statement":
            continue
        tk, src = {c.type for c in s.children}, parsed.text_of(s.child_by_field_name("source")) or ""
        if "*" in tk and not (tk & STAR_EXPORT_EXCLUSIONS) and src.strip("'\"").startswith("."):
            msg = f"index re-exports every name of {src}; export the public names explicitly"
            out.append(Finding(parsed.path, line_of(s), CHECK_ID, Severity.WARNING, msg))
    return out


def check_export_contract(parsed: ParsedFile) -> list[Finding]:
    name = parsed.path[max(parsed.path.rfind("/"), parsed.path.rfind("\\")) + 1 :]
    if parsed.language == "python":
        is_init, has_all = name == PACKAGE_INIT, EXPORT_LIST in parsed.text
        if (not is_init and not has_all) or parsed.is_test:
            return []
        entries = [
            (e, v)
            for node in (_find_export_nodes(parsed) if has_all else ())
            if (seq := node.child_by_field_name("right")) is not None and seq.type in EXPORT_SEQUENCE_KINDS
            for e in seq.named_children
            if (v := _plain_string_text(parsed, e)) is not None
        ]
        reexports = package_reexport_findings(parsed, has_entries=bool(entries)) if is_init else ()
        return [*reexports, *export_list_findings(parsed, entries)]
    is_idx = (name[:dot] if (dot := name.rfind(".")) > 0 else name) == SCRIPT_INDEX_STEM
    return script_findings(parsed) if parsed.language in SCRIPT_LANGUAGE_SET and is_idx else []


CHECK = FileCheck(CHECK_ID, "Export Contracts", SUMMARY, check_export_contract)
