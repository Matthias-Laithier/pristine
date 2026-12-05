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
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, all_nodes, line_of, node_text, top_level_statements, typed_nodes
from pristine.syntax.python_calls import import_bindings, qualified_callee
from pristine.syntax.python_strings import is_constant_string

CHECK_ID, MODEL_KEYWORD = "SAFE-13", "model"
NEUTRAL_SAMPLING = {"temperature": 0.0, "top_p": 1.0}
SCRIPT_SAMPLING = {**NEUTRAL_SAMPLING, "topP": 1.0}
PYTHON_SETTING_KEYS = frozenset({MODEL_KEYWORD, *NEUTRAL_SAMPLING})
SCRIPT_SETTING_KEYS = frozenset({MODEL_KEYWORD, *SCRIPT_SAMPLING})
REQUIRED_TEXT = {"python": tuple(PYTHON_SETTING_KEYS), **dict.fromkeys(SCRIPT_LANGUAGES, tuple(SCRIPT_SETTING_KEYS))}
MENTIONS_SETTING = mentions_any(REQUIRED_TEXT)
NUMBER_KINDS, TYPE_NAME_KINDS = (
    frozenset({"integer", "float"}),
    frozenset({"identifier", "attribute", "string_content"}),
)
TYPED_PARAMETER_KINDS = frozenset({"typed_parameter", "typed_default_parameter"})
BOUND_SOURCE_KINDS = TYPED_PARAMETER_KINDS | {"assignment", "as_pattern"}
DECIMAL = re.compile(r"(\d+\.?\d*|\.\d+)([eE][-+]?\d+)?")
MODEL_FAMILY = re.compile(rf"{script_bindings.MODEL_FAMILIES}|(?<![a-z0-9])o[134](?!\d)", re.IGNORECASE)
VENDOR_PREFIXED, IDENTIFIER_TOKEN = re.compile(r"[\w.-]+/[\w.:@-]+"), re.compile(r"[\w.:@/-]+")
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
    q = qualified_callee(name, bindings) or ""
    return any(q == client or q.startswith(f"{client}.") for client in PYTHON_MODEL_CLIENTS)


def _bound_sources(node: Node) -> Iterator[tuple[Node | None, Node | None]]:
    if node.type == "assignment":
        left = node.child_by_field_name("left")
        yield from ((left, node.child_by_field_name("right")), (left, node.child_by_field_name("type")))
    elif node.type in TYPED_PARAMETER_KINDS:
        yield (
            node.child_by_field_name("name") or next(iter(node.named_children), None),
            node.child_by_field_name("type"),
        )
    elif node.type == "as_pattern":
        yield node.child_by_field_name("alias"), next(iter(node.named_children), None)


def _py_clients(parsed: ParsedFile, bindings: dict[str, str]) -> set[str]:
    return {
        parsed.text_of(t) or ""
        for node in typed_nodes(parsed, *BOUND_SOURCE_KINDS)
        for t, s in _bound_sources(node)
        if t is not None
        and s is not None
        and (
            _is_model_sdk(callee_of(s), bindings)
            if s.type == "call"
            else s.type == "type"
            and any(_is_model_sdk(parsed.text_of(n) or "", bindings) for n in all_nodes(s) if n.type in TYPE_NAME_KINDS)
        )
    }


def _is_client_call(callee: str, bindings: dict[str, str], clients: set[str]) -> bool:
    parts = callee.split(".")
    return _is_model_sdk(callee, bindings) or any(".".join(parts[:i]) in clients for i in range(1, len(parts)))


type SettingRules = tuple[Callable[..., bool], Callable[[Node, float], bool], dict[str, float]]


def _hardcoded(
    values: dict[str, Node], resolve: Callable[[Node], Node], rules: SettingRules, *, is_client: bool
) -> Iterator[tuple[str, Node]]:
    is_model, is_tuned, sampling = rules
    model, names_model = values.get(MODEL_KEYWORD), False
    if model is not None and is_model(resolve(model), is_client=is_client):
        names_model = True
        yield MODEL_KEYWORD, model
    for name, neutral in sampling.items():
        if (is_client or names_model) and (val := values.get(name)) is not None and is_tuned(resolve(val), neutral):
            yield name, val


def _finding(parsed: ParsedFile, name: str, value: Node, literals: dict[str, Node]) -> Finding:
    literal = _resolved(value, literals)
    origin = "" if literal is value else f", a module constant holding {parsed.text_of(literal)},"
    msg = f"'{name}={parsed.text_of(value) or ''}'{origin} hardcodes a model setting at a call site; {FIX}"
    return Finding(parsed.path, line_of(value), CHECK_ID, Severity.WARNING, msg)


def _script_findings(parsed: ParsedFile) -> list[Finding]:
    sb = script_bindings
    candidates = [
        (call, vals)
        for call in parsed.nodes_by_type.get("call_expression", ())
        if (vals := sb.script_options(call)) and not SCRIPT_SETTING_KEYS.isdisjoint(vals)
    ]
    if not candidates:
        return []
    bindings, rules = sb.model_bindings(parsed), (sb.is_script_model, sb.is_script_tuned, SCRIPT_SAMPLING)
    resolve = partial(sb.literal_value, bindings=bindings)
    return [
        _finding(parsed, name, val, {})
        for call, vals in candidates
        for name, val in _hardcoded(vals, resolve, rules, is_client=sb.model_client(call, bindings))
    ]


def _python_candidates(parsed: ParsedFile) -> list[tuple[Node, dict[str, Node]]]:
    by_call: dict[int, tuple[Node, dict[str, Node]]] = {}
    for kw in parsed.nodes_by_type.get("keyword_argument", ()):
        if (name := parsed.text_of(kw.child_by_field_name("name"))) not in PYTHON_SETTING_KEYS:
            continue
        args = kw.parent
        call = None if args is None or args.type != "argument_list" else args.parent
        if call is not None and call.type == "call":
            by_call.setdefault(call.id, (call, {}))[1][name] = kw.child_by_field_name("value") or kw
    return list(by_call.values())


def _python_findings(parsed: ParsedFile) -> list[Finding]:
    if not (candidates := _python_candidates(parsed)):
        return []
    literals = {
        n: v
        for s in top_level_statements(parsed)
        if s.type == "assignment"
        and (n := parsed.text_of(s.child_by_field_name("left"))) is not None
        and (v := s.child_by_field_name("right")) is not None
    }
    bindings, rules = import_bindings(parsed), (_py_model, _py_tuned, NEUTRAL_SAMPLING)
    clients, resolve = _py_clients(parsed, bindings), partial(_resolved, literals=literals)
    findings = [
        _finding(parsed, name, val, literals)
        for call, kw in candidates
        for name, val in _hardcoded(kw, resolve, rules, is_client=_is_client_call(callee_of(call), bindings, clients))
    ]
    return sorted(findings, key=lambda finding: finding.line)


def check_model_settings_literals(parsed: ParsedFile) -> list[Finding]:
    if parsed.is_test or parsed.text.startswith("#!"):
        return []
    return (
        _script_findings(parsed)
        if parsed.language in SCRIPT_LANGUAGES
        else (_python_findings(parsed) if parsed.language == "python" else [])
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
    run=requiring(
        lambda p: (
            not p.is_test
            and p.language in REQUIRED_TEXT
            and not p.text.startswith("#!")
            and ("keyword_argument" if p.language == "python" else "object") in p.nodes_by_type
            and MENTIONS_SETTING(p)
        ),
        check_model_settings_literals,
    ),
)
