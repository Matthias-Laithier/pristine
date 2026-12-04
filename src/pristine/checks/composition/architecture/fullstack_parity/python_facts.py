import ast
from typing import NamedTuple

HTTP_METHODS = frozenset({"get", "post", "put", "patch", "delete"})


class PyFacts(NamedTuple):
    routers: dict[str, tuple[int, str]]
    routes: list[tuple[str, str, str, int]]
    has_include: bool
    mounts: list[tuple[str, str]]
    imports: dict[str, int]
    settings: dict[str, tuple[int, str]]


def dotted(node: ast.expr) -> str | None:
    if isinstance(node, ast.Name):
        return node.id
    return f"{p}.{node.attr}" if isinstance(node, ast.Attribute) and (p := dotted(node.value)) is not None else None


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


def _extract_settings(nodes: list[ast.AST]) -> dict[str, tuple[int, str]]:
    cls_list = [n for n in nodes if isinstance(n, ast.ClassDef)]
    s_cls = (c for c in cls_list if any((dotted(b) or "").endswith("BaseSettings") for b in c.bases))
    fields: dict[str, tuple[int, str]] = {}
    for stmt in (s for cls in s_cls for s in cls.body if isinstance(s, ast.AnnAssign)):
        ann = stmt.annotation.value if isinstance(stmt.annotation, ast.Subscript) else stmt.annotation
        if not isinstance(stmt.target, ast.Name) or (dotted(ann) or "").rsplit(".", 1)[-1] == "ClassVar":
            continue
        if not stmt.target.id.startswith("_") and stmt.target.id != "model_config":
            fields.setdefault(stmt.target.id.lower(), (stmt.lineno, stmt.target.id))
    return fields


def _router_decl(stmt: ast.stmt) -> tuple[str, int, str] | None:
    target = stmt.targets[0] if isinstance(stmt, ast.Assign) and stmt.targets else getattr(stmt, "target", None)
    val = getattr(stmt, "value", None)
    if isinstance(target, ast.Name) and isinstance(val, ast.Call) and (dotted(val.func) or "").endswith("APIRouter"):
        return target.id, stmt.lineno, _kw_str(val, "prefix")
    return None


def analyze_python(text: str) -> PyFacts | None:
    try:
        tree = ast.parse(text)
    except SyntaxError, ValueError:
        return None
    routers = {name: (ln, pfx) for stmt in tree.body if (decl := _router_decl(stmt)) for name, ln, pfx in (decl,)}
    nodes = list(ast.walk(tree))
    funcs = [n for n in nodes if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef))]
    routes = [r for fn in funcs for d in fn.decorator_list if isinstance(d, ast.Call) for r in _dec_routes(d)]
    imps = {a.asname or a.name.split(".")[0]: n.lineno for n in nodes if isinstance(n, ast.Import) for a in n.names}
    imps.update(
        {a.asname or a.name: n.lineno for n in nodes if isinstance(n, ast.ImportFrom) for a in n.names if a.name != "*"}
    )
    inc = [n for n in nodes if isinstance(n, ast.Call) and (dotted(n.func) or "").endswith("include_router")]
    mounts = [(t, p) for c in inc if c.args and (t := dotted(c.args[0])) is not None and (p := _kw_str(c, "prefix"))]
    return PyFacts(routers, routes, bool(inc), mounts, imps, _extract_settings(nodes))
