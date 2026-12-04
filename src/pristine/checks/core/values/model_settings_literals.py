import re
from collections.abc import Callable, Iterator
from functools import partial

lazy from tree_sitter import Node

from pristine.checks.core.values import model_settings_bindings as script_bindings
from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.clients.libraries import PYTHON_MODEL_CLIENTS
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of, calls_of
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of, module_statements, node_text, typed_nodes
from pristine.syntax.python_calls import import_bindings, keyword_values, qualified_callee
from pristine.syntax.python_strings import is_constant_string

CHECK_ID = "SAFE-13"
MODEL_KEYWORD = "model"
NEUTRAL_SAMPLING = {"temperature": 0.0, "top_p": 1.0}
SCRIPT_SAMPLING = {**NEUTRAL_SAMPLING, "topP": 1.0}
PYTHON_SETTING_KEYS = frozenset({MODEL_KEYWORD, *NEUTRAL_SAMPLING})
SCRIPT_SETTING_KEYS = frozenset({MODEL_KEYWORD, *SCRIPT_SAMPLING})
REQUIRED_TEXT = {"python": tuple(PYTHON_SETTING_KEYS), **dict.fromkeys(SCRIPT_LANGUAGES, tuple(SCRIPT_SETTING_KEYS))}
MENTIONS_SETTING = mentions_any(REQUIRED_TEXT)
NUMBER_KINDS = frozenset({"integer", "float"})
TYPE_NAME_KINDS = frozenset({"identifier", "attribute", "string_content"})
TYPED_PARAMETER_KINDS = frozenset({"typed_parameter", "typed_default_parameter"})
BOUND_SOURCE_KINDS = TYPED_PARAMETER_KINDS | {"assignment", "as_pattern"}
DECIMAL = re.compile(r"(\d+\.?\d*|\.\d+)([eE][-+]?\d+)?")
MODEL_FAMILY = re.compile(rf"{script_bindings.MODEL_FAMILIES}|(?<![a-z0-9])o[134](?!\d)", re.IGNORECASE)
VENDOR_PREFIXED = re.compile(r"[\w.-]+/[\w.:@-]+")
IDENTIFIER_TOKEN = re.compile(r"[\w.:@/-]+")
FIX = "read it from a typed configuration field, so a model switch reaches every caller and evals judge it"


def _py_model(node: Node, *, is_client: bool) -> bool:
    text = (node_text(node) or "").strip("'\"")
    if not is_constant_string(node) or IDENTIFIER_TOKEN.fullmatch(text) is None:
        return False
    return is_client or MODEL_FAMILY.search(text) is not None or VENDOR_PREFIXED.fullmatch(text) is not None


def _py_tuned(node: Node, neutral: float) -> bool:
    op = node.named_children[-1] if node.type == "unary_operator" and node.named_children else node
    text = (node_text(op) or "").replace("_", "")
    return op.type in NUMBER_KINDS and not (DECIMAL.fullmatch(text) is not None and float(text) == neutral)


def _resolved(value: Node, literals: dict[str, Node]) -> Node:
    return literals.get(node_text(value) or "", value) if value.type == "identifier" else value


def _is_model_sdk(name: str, bindings: dict[str, str]) -> bool:
    qualified = qualified_callee(name, bindings) or ""
    return any(qualified == client or qualified.startswith(f"{client}.") for client in PYTHON_MODEL_CLIENTS)


def _bound_sources(node: Node) -> Iterator[tuple[Node | None, Node | None]]:
    if node.type == "assignment":
        left = node.child_by_field_name("left")
        yield from ((left, node.child_by_field_name("right")), (left, node.child_by_field_name("type")))
    elif node.type in TYPED_PARAMETER_KINDS:
        name = node.child_by_field_name("name") or next(iter(node.named_children), None)
        yield name, node.child_by_field_name("type")
    elif node.type == "as_pattern":
        yield node.child_by_field_name("alias"), next(iter(node.named_children), None)


def _py_clients(parsed: ParsedFile, bindings: dict[str, str]) -> set[str]:
    return {
        node_text(target) or ""
        for node in typed_nodes(parsed, *BOUND_SOURCE_KINDS)
        for target, source in _bound_sources(node)
        if target is not None
        and source is not None
        and (
            _is_model_sdk(callee_of(source), bindings)
            if source.type == "call"
            else source.type == "type"
            and any(_is_model_sdk(node_text(n) or "", bindings) for n in all_nodes(source) if n.type in TYPE_NAME_KINDS)
        )
    }


def _is_client_call(callee: str, bindings: dict[str, str], clients: set[str]) -> bool:
    parts = callee.split(".")
    return _is_model_sdk(callee, bindings) or any(".".join(parts[:i]) in clients for i in range(1, len(parts)))


def _hardcoded(
    values: dict[str, Node],
    resolve: Callable[[Node], Node],
    is_model: Callable[..., bool],
    is_tuned: Callable[[Node, float], bool],
    sampling: dict[str, float],
    *,
    is_client: bool,
) -> Iterator[tuple[str, Node]]:
    model, names_model = values.get(MODEL_KEYWORD), False
    if model is not None and is_model(resolve(model), is_client=is_client):
        names_model = True
        yield MODEL_KEYWORD, model
    for name, neutral in sampling.items():
        if (is_client or names_model) and (val := values.get(name)) is not None and is_tuned(resolve(val), neutral):
            yield name, val


def _finding(parsed: ParsedFile, name: str, value: Node, literals: dict[str, Node]) -> Finding:
    literal = _resolved(value, literals)
    origin = "" if literal is value else f", a module constant holding {node_text(literal)},"
    message = f"'{name}={node_text(value) or ''}'{origin} hardcodes a model setting at a call site; {FIX}"
    return Finding(parsed.path, line_of(value), CHECK_ID, Severity.WARNING, message)


def _script_findings(parsed: ParsedFile) -> list[Finding]:
    sb = script_bindings
    candidates = [
        (call, vals)
        for call in parsed.nodes_of("call_expression")
        if (vals := sb.script_options(call)) and not SCRIPT_SETTING_KEYS.isdisjoint(vals)
    ]
    if not candidates:
        return []
    bindings = sb.model_bindings(parsed)
    resolve = partial(sb.literal_value, bindings=bindings)
    return [
        _finding(parsed, name, val, {})
        for call, vals in candidates
        for name, val in _hardcoded(
            vals,
            resolve,
            sb.is_script_model,
            sb.is_script_tuned,
            SCRIPT_SAMPLING,
            is_client=sb.model_client(call, bindings),
        )
    ]


def _python_findings(parsed: ParsedFile) -> list[Finding]:
    if not parsed.nodes_of("keyword_argument"):
        return []
    candidates = [
        (callee, kw)
        for _, callee, args in calls_of(parsed, "call")
        if (kw := keyword_values(args)) and not PYTHON_SETTING_KEYS.isdisjoint(kw)
    ]
    if not candidates:
        return []
    literals = {
        name: value
        for stmt in module_statements(parsed.root)
        if stmt.type == "assignment"
        and (name := node_text(stmt.child_by_field_name("left"))) is not None
        and (value := stmt.child_by_field_name("right")) is not None
    }
    bindings = import_bindings(parsed)
    clients = _py_clients(parsed, bindings)
    resolve = partial(_resolved, literals=literals)
    findings = [
        _finding(parsed, name, val, literals)
        for callee, kw in candidates
        for name, val in _hardcoded(
            kw, resolve, _py_model, _py_tuned, NEUTRAL_SAMPLING, is_client=_is_client_call(callee, bindings, clients)
        )
    ]
    return sorted(findings, key=lambda finding: finding.line)


def check_model_settings_literals(parsed: ParsedFile) -> list[Finding]:
    if parsed.is_test or parsed.text.startswith("#!"):
        return []
    if parsed.language in SCRIPT_LANGUAGES:
        return _script_findings(parsed)
    return _python_findings(parsed) if parsed.language == "python" else []


def may_hardcode_settings(parsed: ParsedFile) -> bool:
    return (
        not parsed.is_test
        and parsed.language in REQUIRED_TEXT
        and not parsed.text.startswith("#!")
        and MENTIONS_SETTING(parsed)
    )


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Hardcoded Model Settings",
    summary=(
        "Python and JS/TS calls passing a literal model identifier or a literal temperature or top_p/topP, directly or "
        "through a same-module literal constant. Any literal model counts on a call to a model SDK client "
        "(openai, anthropic, mistralai, google.generativeai, cohere) resolved through imports, assignments, "
        "annotations, and with-statements; elsewhere, a literal naming a known model family or a vendor-prefixed "
        "model marks the call. Temperature 0, top_p 1, tests, and shebang scripts are exempt."
    ),
    run=requiring(may_hardcode_settings, check_model_settings_literals),
)
