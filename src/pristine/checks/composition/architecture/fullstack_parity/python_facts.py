import ast
from collections.abc import Iterator
from typing import NamedTuple

from pristine.checks.composition.ast_names import dotted_name as dotted
from pristine.imports.python_statements import parse_python_ast

HTTP_METHODS = frozenset({"get", "post", "put", "patch", "delete"})
_BODY_ONLY = (
    ast.FunctionDef,
    ast.AsyncFunctionDef,
    ast.ClassDef,
    ast.With,
    ast.AsyncWith,
    ast.ExceptHandler,
    ast.match_case,
)
_BODY_ORELSE = (ast.If, ast.For, ast.AsyncFor, ast.While)
_TRY_NODES = (ast.Try, ast.TryStar)


class PyFacts(NamedTuple):
    routers: dict[str, tuple[int, str]]
    routes: list[tuple[str, str, str, int]]
    has_include: bool
    mounts: list[tuple[str, str]]
    imports: dict[str, tuple[int, str | None]]
    settings: dict[str, tuple[int, str]]


def _iter_stmts(body: list[ast.stmt]) -> Iterator[ast.AST]:
    pending: list[ast.AST] = list(reversed(body))
    while pending:
        node = pending.pop()
        yield node
        if isinstance(node, _BODY_ONLY):
            pending.extend(reversed(node.body))
        elif isinstance(node, _BODY_ORELSE):
            pending.extend(reversed(node.orelse))
            pending.extend(reversed(node.body))
        elif isinstance(node, _TRY_NODES):
            pending.extend(reversed(node.finalbody))
            pending.extend(reversed(node.orelse))
            pending.extend(reversed(node.handlers))
            pending.extend(reversed(node.body))
        elif isinstance(node, ast.Match):
            pending.extend(reversed(node.cases))


def _kw_str(call: ast.Call, name: str) -> str:
    node = next((kw.value for kw in call.keywords if kw.arg == name), None)
    return node.value if isinstance(node, ast.Constant) and isinstance(node.value, str) else ""


def _dec_routes(dec: ast.Call) -> list[tuple[str, str, str, int]]:
    if not isinstance(dec.func, ast.Attribute) or (recv := dotted(dec.func.value)) is None:
        return []
    arg0 = dec.args[0] if dec.args else None
    raw = arg0.value if isinstance(arg0, ast.Constant) and isinstance(arg0.value, str) else _kw_str(dec, "path")
    if dec.func.attr in HTTP_METHODS:
        return [(recv, dec.func.attr.upper(), raw, dec.lineno)]
    kw = next((k.value for k in dec.keywords if k.arg == "methods"), None) if dec.func.attr == "api_route" else None
    elts = kw.elts if isinstance(kw, (ast.List, ast.Tuple, ast.Set)) else ()
    methods = (e.value.upper() for e in elts if isinstance(e, ast.Constant) and isinstance(e.value, str))
    return [(recv, m, raw, dec.lineno) for m in methods]


def _assign_pair(stmt: ast.stmt) -> tuple[str, ast.expr | None] | None:
    if isinstance(stmt, ast.Assign) and len(stmt.targets) == 1 and isinstance(stmt.targets[0], ast.Name):
        return stmt.targets[0].id, stmt.value
    if isinstance(stmt, ast.AnnAssign) and isinstance(stmt.target, ast.Name):
        return stmt.target.id, stmt.value
    return None


def _dict_str(node: ast.Dict, key: str) -> str:
    for k, v in zip(node.keys, node.values, strict=False):
        if isinstance(k, ast.Constant) and k.value == key and isinstance(v, ast.Constant) and isinstance(v.value, str):
            return v.value
    return ""


def _class_config_prefix(cls: ast.ClassDef) -> str:
    for inner in cls.body:
        pair = _assign_pair(inner)
        if pair and pair[0] == "env_prefix" and isinstance(pair[1], ast.Constant) and isinstance(pair[1].value, str):
            return pair[1].value
    return ""


def _env_prefix(cls: ast.ClassDef) -> str:
    for stmt in cls.body:
        if isinstance(stmt, ast.ClassDef) and stmt.name == "Config" and (prefix := _class_config_prefix(stmt)):
            return prefix
        pair = _assign_pair(stmt)
        if pair is None or pair[0] != "model_config":
            continue
        if isinstance(pair[1], ast.Call):
            return _kw_str(pair[1], "env_prefix")
        if isinstance(pair[1], ast.Dict):
            return _dict_str(pair[1], "env_prefix")
    return ""


def _record_settings_class(cls: ast.ClassDef, fields: dict[str, tuple[int, str]]) -> None:
    if not any((dotted(b) or "").endswith("BaseSettings") for b in cls.bases):
        return
    prefix = _env_prefix(cls)
    for stmt in cls.body:
        if not isinstance(stmt, ast.AnnAssign) or not isinstance(stmt.target, ast.Name):
            continue
        ann = stmt.annotation.value if isinstance(stmt.annotation, ast.Subscript) else stmt.annotation
        if (dotted(ann) or "").rsplit(".", 1)[-1] == "ClassVar":
            continue
        if not stmt.target.id.startswith("_") and stmt.target.id != "model_config":
            fields.setdefault(f"{prefix}{stmt.target.id}".lower(), (stmt.lineno, stmt.target.id))


def _router_decl(stmt: ast.stmt) -> tuple[str, int, str] | None:
    target = stmt.targets[0] if isinstance(stmt, ast.Assign) and stmt.targets else getattr(stmt, "target", None)
    val = getattr(stmt, "value", None)
    if isinstance(target, ast.Name) and isinstance(val, ast.Call) and (dotted(val.func) or "").endswith("APIRouter"):
        return target.id, stmt.lineno, _kw_str(val, "prefix")
    return None


def _include_router_target(call: ast.Call) -> str | None:
    arg = call.args[0] if call.args else next((kw.value for kw in call.keywords if kw.arg == "router"), None)
    return dotted(arg) if arg is not None else None


def _record_imports(node: ast.AST, imps: dict[str, tuple[int, str | None]]) -> None:
    if isinstance(node, ast.Import):
        imps.update((alias.asname or alias.name.split(".")[0], (node.lineno, None)) for alias in node.names)
    elif isinstance(node, ast.ImportFrom):
        imps.update(
            (alias.asname or alias.name, (node.lineno, alias.name)) for alias in node.names if alias.name != "*"
        )


def _fn_routes(stmt: ast.FunctionDef | ast.AsyncFunctionDef) -> list[tuple[str, str, str, int]]:
    return [r for d in stmt.decorator_list if isinstance(d, ast.Call) for r in _dec_routes(d)]


def _collect_stmt_facts(
    body: list[ast.stmt], *, want_routes: bool, want_settings: bool, want_include: bool
) -> tuple[list[tuple[str, str, str, int]], dict[str, tuple[int, str]], dict[str, tuple[int, str | None]]]:
    routes: list[tuple[str, str, str, int]] = []
    settings: dict[str, tuple[int, str]] = {}
    imps: dict[str, tuple[int, str | None]] = {}
    for stmt in _iter_stmts(body):
        if want_routes and isinstance(stmt, (ast.FunctionDef, ast.AsyncFunctionDef)) and stmt.decorator_list:
            routes.extend(_fn_routes(stmt))
        elif want_settings and isinstance(stmt, ast.ClassDef):
            _record_settings_class(stmt, settings)
        elif want_include:
            _record_imports(stmt, imps)
    return routes, settings, imps


def analyze_python(text: str, *, tree: ast.Module | None = None) -> PyFacts | None:
    parsed = parse_python_ast(text) if tree is None else tree
    if parsed is None:
        return None
    routers = (
        {name: (ln, pfx) for stmt in parsed.body if (decl := _router_decl(stmt)) for name, ln, pfx in (decl,)}
        if "APIRouter" in text
        else {}
    )
    want_routes, want_settings, want_include = "@" in text, "BaseSettings" in text, "include_router" in text
    routes, settings, imps = (
        _collect_stmt_facts(
            parsed.body, want_routes=want_routes, want_settings=want_settings, want_include=want_include
        )
        if want_routes or want_settings or want_include
        else ([], {}, {})
    )
    inc = (
        [n for n in ast.walk(parsed) if isinstance(n, ast.Call) and (dotted(n.func) or "").endswith("include_router")]
        if want_include
        else []
    )
    mounts = [(t, _kw_str(c, "prefix")) for c in inc if (t := _include_router_target(c)) is not None]
    return PyFacts(routers, routes, bool(inc), mounts, imps, settings)
