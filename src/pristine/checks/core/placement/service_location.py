import re
from bisect import bisect_left
from collections import defaultdict
from itertools import accumulate
from pathlib import Path, PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import heads
from pristine.clients.injection import python_injected_clients
from pristine.clients.libraries import PYTHON_CLIENTS, PYTHON_ENTRY_POINTS, SCRIPT_CLIENTS, SCRIPT_ENTRY_POINTS
from pristine.clients.python_imports import is_type_checking_only, qualified
from pristine.clients.tables import ClientImport, ClientTable, client_table, library_names
from pristine.contract import ContractError, contract_relative, load_contract
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_scopes import ancestors

CHECK_ID, SERVICES_DIRECTORY = "STR-6", "services"
PYTHON_ALL = frozenset((*PYTHON_CLIENTS, *PYTHON_ENTRY_POINTS))
PYTHON_ENTRY_PREFIXES = frozenset(
    ".".join(p[:i]) for n in PYTHON_ENTRY_POINTS for p in (n.split("."),) for i in range(1, len(p) + 1)
)
PYTHON_TAILS = {
    p: tuple(dict.fromkeys(n.rsplit(".", 1)[-1] for n in PYTHON_ALL if n.startswith(f"{p}.")))
    for p in frozenset(".".join(q[:i]) for n in PYTHON_ALL for q in (n.split("."),) for i in range(1, len(q)))
    - PYTHON_ALL
}
PYTHON_HEADS = frozenset(heads(PYTHON_ALL, "."))
SCRIPT_HEADS = heads((*SCRIPT_CLIENTS, *SCRIPT_ENTRY_POINTS), "/")
SCRIPT_SOURCE_RE = re.compile(r"""['"`](?:""" + "|".join(map(re.escape, SCRIPT_HEADS)) + r""")['"`/]""")
SCRIPT_HEAD_SET, DOTTED_PATH = frozenset(SCRIPT_HEADS), re.compile(r"[A-Za-z_$][\w$]*(\.[A-Za-z_$][\w$]*)+")
COMPOSITION_ROOT_NAMES = frozenset(
    {"main.py", "__main__.py", "app.py", "main.ts", "index.ts", "server.ts", "main.js", "index.js", "server.js"}
)


def _matches_dir(path: str, entry: str, root_dir: str | None) -> bool:
    if not (c := entry.strip().strip("/")):
        return False
    if "/" not in c and "*" not in c:
        return c in PurePath(path).parent.parts
    return (rel := PurePath(contract_relative(path, root_dir))).full_match(c) or rel.full_match(f"{c}/**")


def is_in_service_dir(path: str) -> bool:
    if SERVICES_DIRECTORY in PurePath(path).parent.parts:
        return True
    try:
        contract = load_contract(Path(path))
    except ContractError:
        return False
    return any(_matches_dir(path, e, contract.root_dir) for e in contract.service_dirs)


def _python_called_refs(p: ParsedFile, roots: set[str]) -> set[str]:
    refs, text, is_ascii, first = set[str](), p.text, p.is_ascii, {r[0] for r in roots if r}
    for call in p.nodes_by_type.get("call", ()):
        if (is_ascii and text[call.start_byte] not in first) or call.parent is None:
            continue
        if call.parent.type == "raise_statement" or (fn := call.named_child(0)) is None:
            continue
        raw = p.text_of(fn) or ""
        parts = ("".join(raw.split()) if " " in raw or "\n" in raw else raw).split("(", 1)[0].split(".")
        if parts[0] not in roots:
            continue
        refs.update(accumulate(parts, lambda a, b: f"{a}.{b}"))
    return refs


def _from_stmt(p: ParsedFile, stmt: Node, table: ClientTable) -> tuple[list[tuple[int, str, str, str]], bool]:
    mn = stmt.child_by_field_name("module_name")
    if mn is None or mn.type != "dotted_name" or (m := p.text_of(mn) or "").partition(".")[0] not in PYTHON_HEADS:
        return [], False
    out: list[tuple[int, str, str, str]] = []
    m_pkg, tc, ln, inj = table.package_of(m, table.packages) is not None, None, line_of(stmt), False
    for n in stmt.children_by_field_name("name"):
        imp = p.text_of(n.child_by_field_name("name") or n) or ""
        full = f"{m}.{imp}" if imp else m
        inj = inj or full in PYTHON_ENTRY_PREFIXES
        if (m_pkg or table.package_of(full, table.packages) is not None) and not (
            tc := is_type_checking_only(stmt) if tc is None else tc
        ):
            out.append((ln, m, imp, p.text_of(n.child_by_field_name("alias")) or imp))
    return out, inj


def _plain_stmt(p: ParsedFile, stmt: Node, table: ClientTable) -> tuple[list[tuple[int, str, str]], bool]:
    tc, ln, out, inj = None, line_of(stmt), list[tuple[int, str, str]](), False
    for n in stmt.children_by_field_name("name"):
        if (m := p.text_of(n.child_by_field_name("name") or n) or "").partition(".")[0] not in PYTHON_HEADS:
            continue
        inj, tails = inj or m in PYTHON_ENTRY_PREFIXES, PYTHON_TAILS.get(m)
        ok = (
            (not p.is_ascii or any(t in p.text for t in tails))
            if tails is not None
            else m in PYTHON_ALL or bool(table.package_of(m, PYTHON_ALL))
        )
        if ok and not (tc := is_type_checking_only(stmt) if tc is None else tc):
            out.append((ln, m, p.text_of(n.child_by_field_name("alias")) or m))
    return out, inj


def _has_class_until(node: Node, stop: Node | None = None) -> bool:
    return next((a != stop for a in ancestors(node) if a == stop or a.type == "class_definition"), False)


def _param_called(p: ParsedFile, fn: Node, param: str, calls: list[Node], starts: list[int]) -> bool:
    idx, end, pref = bisect_left(starts, fn.start_byte), fn.end_byte, f"{param}."
    while idx < len(calls) and starts[idx] < end:
        call, idx = calls[idx], idx + 1
        if (callee := call.named_child(0)) is None or callee.type != "attribute":
            continue
        s = p.text_of(callee) or ""
        raw = "".join(s.split()) if " " in s or "\n" in s else s
        if raw.startswith(pref) and DOTTED_PATH.fullmatch(raw) and not _has_class_until(call, fn):
            return True
    return False


def _fast_injected(p: ParsedFile) -> list[tuple[str, int]]:
    by_type, binds = p.nodes_by_type, import_bindings(p)
    heads_t = tuple(k for k, v in binds.items() if v in PYTHON_ENTRY_PREFIXES)
    if not heads_t:
        return []
    ann_match = lambda n: (
        t if (t := p.text_of(n.child_by_field_name("type")) or "") and any(h in t for h in heads_t) else ""
    )
    if any(ann_match(n) for n in by_type.get("assignment", ())):
        return list(python_injected_clients(p))
    calls, res = by_type.get("call", []), list[tuple[str, int]]()
    starts = [c.start_byte for c in calls]
    for node in (*by_type.get("typed_parameter", ()), *by_type.get("typed_default_parameter", ())):
        if not (txt := ann_match(node)):
            continue
        fn = node.parent.parent if node.parent is not None else None
        if "[" in txt or "|" in txt or (fn is not None and _has_class_until(fn)):
            return list(python_injected_clients(p))
        ep, nm = qualified_callee(txt, binds), node.child_by_field_name("name") or next(iter(node.named_children), None)
        if ep not in PYTHON_ENTRY_POINTS or not fn or not nm or nm.type != "identifier":
            continue
        if _param_called(p, fn, p.text_of(nm) or "", calls, starts):
            res.append((ep, line_of(node)))
    return res


def _python_clients(p: ParsedFile, table: ClientTable) -> list[ClientImport]:
    bt = p.nodes_by_type
    f_res = [_from_stmt(p, s, table) for s in bt.get("import_from_statement", ())]
    p_res = [_plain_stmt(p, s, table) for s in bt.get("import_statement", ())]
    frm, plain = [i for xs, _ in f_res for i in xs], [i for xs, _ in p_res for i in xs]
    inj = any(h for _, h in (*f_res, *p_res))
    if not plain and not frm and not inj:
        return []
    pb = {b for _, _, b in plain}
    roots = {b.partition(".")[0] for b in pb} | {b for _, _, _, b in frm}
    called = _python_called_refs(p, roots) if roots else set[str]()
    uses: dict[str, set[str]] = defaultdict(set)
    for a in bt.get("attribute", ()) if pb else ():
        if (own := p.text_of(a.child_by_field_name("object"))) in pb:
            uses[own].add(p.text_of(a.child_by_field_name("attribute")) or "")
    targets = [(qualified(m, a), ln) for ln, m, b in plain for a in (uses.get(b) or {""}) if qualified(b, a) in called]
    targets.extend((qualified(m, imp), ln) for ln, m, imp, b in frm if b in called)
    targets.extend(_fast_injected(p) if inj else ())
    return table.matches(targets, table.packages)


def check_service_location(parsed: ParsedFile) -> list[Finding]:
    table, name = client_table(parsed.language), parsed.pure_path.name
    if table is None or parsed.is_test or name in COMPOSITION_ROOT_NAMES:
        return []
    if name.endswith(".d.ts") or ".stories." in name or SERVICES_DIRECTORY in parsed.pure_path.parent.parts:
        return []
    bt = parsed.nodes_by_type
    if parsed.language == "python":
        clients = _python_clients(parsed, table)
    else:
        srcs = (
            (parsed.text_of(s.child_by_field_name("source")) or "").strip("'\"`")
            for s in bt.get("import_statement", ())
        )
        has_s = any(s.split("/", 1)[0] in SCRIPT_HEAD_SET for s in srcs) or (
            ("import" in bt or "require" in parsed.text) and SCRIPT_SOURCE_RE.search(parsed.text) is not None
        )
        clients = table.clients(parsed) if has_s else []
    if not clients or is_in_service_dir(parsed.path):
        return []
    msg = f"imports external-system client library {library_names(clients)} outside a services/ folder; wrap it in a service under services/ and build it in the composition root"
    return [Finding(parsed.path, min(c.line for c in clients), CHECK_ID, Severity.WARNING, msg)]


CHECK = FileCheck(
    CHECK_ID,
    "Service Placement",
    "Files importing an external-system client library (HTTP, cloud SDK, database, broker, LLM, mail) outside "
    "a services/ folder. Tests, composition roots, and type-only imports are exempt.",
    check_service_location,
)
