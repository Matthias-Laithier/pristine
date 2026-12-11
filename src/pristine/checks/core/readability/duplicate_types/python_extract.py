import ast

from pristine.checks.composition.ast_names import dotted_name
from pristine.imports.repository.session import parsed_ast

PYTHON_MARKERS = ("BaseModel", "dataclass", "TypedDict")
MODEL_BASES = frozenset({"BaseModel", "TypedDict"})
SKIP_BASES = frozenset({"BaseModel", "TypedDict", "Generic", "Protocol", "object"})
MIN_FIELDS = 3
EMPTY_BASES: frozenset[str] = frozenset[str]()
type ExtractedType = tuple[str, int, frozenset[str], frozenset[str]]


def _last_name(expr: ast.expr) -> str:
    target = expr.value if isinstance(expr, ast.Subscript) else expr
    return (dotted_name(target) or "").rsplit(".", 1)[-1]


def _is_dataclass(cls: ast.ClassDef) -> bool:
    for dec in cls.decorator_list:
        target = dec.func if isinstance(dec, ast.Call) else dec
        if _last_name(target) == "dataclass":
            return True
    return False


def _class_bases(cls: ast.ClassDef) -> tuple[bool, frozenset[str]]:
    names = [name for base in cls.bases if (name := _last_name(base))]
    if "BaseSettings" in names:
        return False, EMPTY_BASES
    is_model = _is_dataclass(cls) or any(name in MODEL_BASES for name in names)
    extra = frozenset(name for name in names if name not in SKIP_BASES)
    return is_model, extra


def _class_fields(cls: ast.ClassDef) -> frozenset[str]:
    fields: set[str] = set()
    for stmt in cls.body:
        if not isinstance(stmt, ast.AnnAssign) or not isinstance(stmt.target, ast.Name):
            continue
        name = stmt.target.id
        if name.startswith("_") or name == "model_config" or _last_name(stmt.annotation) == "ClassVar":
            continue
        fields.add(name)
    return frozenset(fields)


def extract_python_types(path: str, text: str) -> list[ExtractedType]:
    if "class " not in text or not any(marker in text for marker in PYTHON_MARKERS):
        return []
    tree = parsed_ast(path, text)
    if tree is None:
        return []
    extracted: list[ExtractedType] = []
    for stmt in tree.body:
        if not isinstance(stmt, ast.ClassDef):
            continue
        is_model, bases = _class_bases(stmt)
        if not is_model:
            continue
        fields = _class_fields(stmt)
        if len(fields) >= MIN_FIELDS:
            extracted.append((stmt.name, stmt.lineno, fields, bases))
    return extracted
