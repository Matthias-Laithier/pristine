import re
from bisect import bisect_left
from operator import attrgetter

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, line_of
from pristine.syntax.python_calls import import_bindings, qualified_callee

type WorkSpec = tuple[str, Severity]
type CompiledSpec = tuple[re.Pattern[str], dict[str, tuple[int, WorkSpec]]]

CHECK_ID, PREVIEW_LENGTH, _START = "DEP-5", 60, attrgetter("start_byte")
ENTRYPOINT_PATH = re.compile(
    r"(.*/)?((__main__|manage|setup|noxfile|tasks|(alembic|migrations)/env)\.py|[^/]+\.config\.\w+|(scripts|bin|examples)/.+)"
)
MAIN_GUARD = re.compile(r"\(?(__name__==['\"]__main__['\"]|['\"]__main__['\"]==__name__|require\.main===module)\)?")
SUBJECT_FIELDS = {"call": "function", "call_expression": "function", "new_expression": "constructor"}
JS_CLASS = frozenset(("class_declaration", "abstract_class_declaration", "class"))
JS_FIELD = frozenset(("public_field_definition", "field_definition"))
PY_STOP = frozenset(("import_statement", "import_from_statement", "typed_parameter", "comment"))
JS_STOP = (FUNCTION_KINDS - {"method_definition"}) | {"decorator", "generator_function", "import_statement", "comment"}
JS_STOP |= {"interface_declaration", "type_alias_declaration"}
JS_ENV = frozenset(("member_expression", "subscript_expression", "variable_declarator"))
_E, _W = Severity.ERROR, Severity.WARNING
ENV, FILE_ACCESS = ("environment read", _E), ("file access", _E)
NETWORK, PROCESS = ("network call or client construction", _E), ("thread or process start", _E)
SIGNAL, OUTPUT = ("signal handler registration", _E), ("output or logging", _W)
DOTENV, ASYNC_PRIM = ("dotenv loading", _E), ("asyncio primitive construction", _E)
SUMMARY = "Known env, file, network, process, signal, dotenv, asyncio primitive, and output work in eager module expressions. Python eager class expressions and JS/TS static fields, blocks and computed names are included. Main guards, tests and recognized entrypoints are exempt."
_PN = r"(requests|httpx)\.(get|post|put|patch|delete|head|request|Session|(Async)?Client)|boto3\.(client|resource|Session)|(redis\.)?(Strict)?Redis(\.from_url)?|redis\.from_url|(sqlalchemy\.)?create_(async_)?engine|(pymongo\.)?MongoClient|AsyncIOMotorClient|(psycopg2?|sqlite3|pymysql|asyncpg)\.connect|(urllib\.request\.)?urlopen|(openai\.)?(Async)?OpenAI|(anthropic\.)?(Async)?Anthropic|(mistralai\.)?Mistral|QdrantClient|socket\.(socket|create_connection)"
_PF = r"(io\.|codecs\.)?open|os\.(makedirs|mkdir|listdir|scandir|remove|unlink)|.+?\.(read_text|read_bytes|write_text|write_bytes|mkdir|touch)"
_PP = r"subprocess\.(run|call|check_call|check_output|Popen)|os\.(system|popen|fork)|.*(Thread|Process|Timer)\(.*\)\.start"
_PO = r"print|pprint|sys\.(stdout|stderr)\.write|logging\.(basicConfig|config\.\w+)|(logging|logger|log|LOGGER)\.(debug|info|warning|error|exception|critical)"
_JW = r"PrismaClient|I?Redis|Pool|MongoClient|OpenAI|Anthropic|Mistral|Sequelize|Stripe|WebSocket|(S3|DynamoDB|SQS|SNS|SecretsManager|Lambda)Client"
_EX = frozenset(("AsyncClient", "StrictRedis", "create_engine", "create_async_engine", "AsyncOpenAI", "AsyncAnthropic"))


def _cs(*specs: tuple[str, WorkSpec]) -> CompiledSpec:
    p = re.compile("|".join(f"(?P<g{i}>{r})" for i, (r, _) in enumerate(specs)))
    return p, {f"g{i}": (i, w) for i, (_, w) in enumerate(specs)}


_PY_CALL = _cs(
    (r"(os\.)?getenv", ENV),
    (_PF, FILE_ACCESS),
    (_PN, NETWORK),
    (_PP, PROCESS),
    (r"signal\.signal", SIGNAL),
    (_PO, OUTPUT),
    (r"(dotenv\.)?(load_dotenv|dotenv_values)", DOTENV),
    (r"asyncio\.(Lock|Semaphore|BoundedSemaphore|Event|Queue|Condition)", ASYNC_PRIM),
)
_JS_CALL = _cs(
    (r"(fs|fsp|fs\.promises)\.\w+|(readFile|writeFile|appendFile|exists|mkdir|readdir|stat)Sync", FILE_ACCESS),
    (r"fetch|axios\.(get|post|put|patch|delete|request)|mongoose\.connect|(\w+\.)?createClient|createPool", NETWORK),
    (r"(child_process\.)?(exec|spawn|execFile)(Sync)?", PROCESS),
    (r"process\.(on|once)", SIGNAL),
    (r"console\.\w+", OUTPUT),
    (r"dotenv\.config|require\(['\"]dotenv['\"]\)\.config", DOTENV),
)
_JS_P = {
    "member_expression": _cs((r"process\.env\.(?!NEXT_PUBLIC_|NODE_ENV\b)\w+", ENV)),
    "subscript_expression": _cs((r"process\.env\[.+\]", ENV)),
    "variable_declarator": _cs((r"\{.*\}=process\.env", ENV)),
    "call_expression": _JS_CALL,
    "new_expression": _cs((_JW, NETWORK), (r"Worker", PROCESS)),
    "expression_statement": _cs((r"require\(['\"]dotenv/config['\"]\);?", DOTENV)),
    "import_statement": _cs((r"import['\"]dotenv/config['\"];?", DOTENV)),
}
_PY_P = {"attribute": _cs((r"os\.environ", ENV)), "call": _PY_CALL}
PATTERNS = {"python": _PY_P} | {lang: _JS_P for lang in SCRIPT_LANGUAGES}
PY_TAILS = frozenset(re.findall(r"[A-Za-z_]\w+", _PY_CALL[0].pattern)) | _EX


def _allows(par: Node, ch: Node, n: Node, *, py: bool) -> bool:
    pk = par.type
    if not py:
        if pk in JS_CLASS:
            return ch.type in {"class_heritage", "class_body", "decorator"}
        ok = (pk not in JS_FIELD and pk != "method_definition") or ch.type == "decorator"
        ok = ok or (ch.type == "computed_property_name" and ch == par.child_by_field_name("name"))
        st = pk in JS_FIELD and ch == par.child_by_field_name("value") and any(c.type == "static" for c in par.children)
        return ok or st
    if pk in ("assignment", "class_definition"):
        f = ("left", "right") if pk == "assignment" else ("superclasses", "body")
        return ch in (par.child_by_field_name(f[0]), par.child_by_field_name(f[1]))
    if pk in ("function_definition", "lambda"):
        kids = ps.named_children if (ps := par.child_by_field_name("parameters")) is not None else ()
        vs = (v for c in kids if "default_" in c.type and (v := c.child_by_field_name("value")) is not None)
        return any(v.start_byte <= n.start_byte and n.end_byte <= v.end_byte for v in vs)
    if pk != "generator_expression":
        return True
    fc = next((c for c in par.named_children if c.type == "for_in_clause"), None)
    it = None if fc is None else fc.child_by_field_name("right")
    return it is not None and it.start_byte <= n.start_byte and n.end_byte <= it.end_byte


def _is_eager(p: ParsedFile, node: Node, *, py: bool, guard: bool) -> bool:
    stop, ch, par = PY_STOP if py else JS_STOP, node, node.parent
    while par is not None:
        if par.type in stop:
            return False
        cond = par.child_by_field_name("condition") if guard and par.type == "if_statement" else None
        is_main = cond is not None and MAIN_GUARD.fullmatch("".join((p.text_of(cond) or "").split())) is not None
        if (is_main and ch not in par.children_by_field_name("alternative")) or not _allows(par, ch, node, py=py):
            return False
        ch, par = par, par.parent
    return True


def _skips(bt: dict[str, list[Node]], *, py: bool) -> list[tuple[int, int]]:
    js_skip = ("arrow_function", "function_declaration", "function_expression", "generator_function_declaration")
    nodes = bt.get("function_definition" if py else "method_definition", ())
    raw = [(b.start_byte, b.end_byte) for n in nodes if (b := n.child_by_field_name("body")) is not None]
    raw = raw if py else sorted(raw + [(n.start_byte, n.end_byte) for k in js_skip for n in bt.get(k, ())])
    merged = raw[:1]
    for s, e in raw[1:]:
        merged[-1:] = [(merged[-1][0], max(merged[-1][1], e))] if s <= merged[-1][1] else [merged[-1], (s, e)]
    return merged


def _outside(nodes: list[Node], skips: list[tuple[int, int]]) -> list[Node]:
    if not skips:
        return nodes
    out, si, i = list[Node](), 0, 0
    while i < len(nodes):
        while si < len(skips) and skips[si][1] <= nodes[i].start_byte:
            si += 1
        if si < len(skips) and skips[si][0] <= nodes[i].start_byte:
            i = bisect_left(nodes, skips[si][1], i + 1, key=_START)
            continue
        out.append(nodes[i])
        i += 1
    return out


def _is_exempt_destructure(p: ParsedFile, node: Node) -> bool:
    pat = node.child_by_field_name("name")
    if pat is None or pat.type != "object_pattern" or not (kids := pat.named_children):
        return False
    sh, flds = "shorthand_property_identifier_pattern", {"object_assignment_pattern": "left", "pair_pattern": "key"}
    ns = [c.child_by_field_name(flds[c.type]) if c.type in flds else c if c.type == sh else None for c in kids]
    return all((k := p.text_of(n)) is not None and (k == "NODE_ENV" or k.startswith("NEXT_PUBLIC_")) for n in ns)


def _match(p: ParsedFile, n: Node, sp: CompiledSpec, bnd: list[dict[str, str] | None], *, flt: bool) -> WorkSpec | None:
    kind, fn = n.type, n if (f := SUBJECT_FIELDS.get(n.type)) is None else n.child_by_field_name(f)
    if kind == "attribute" and p.text_of(n.child_by_field_name("attribute")) != "environ":
        return None
    if flt and kind == "call" and fn is not None:
        tl = fn.child_by_field_name("attribute") if fn.type == "attribute" else fn
        if tl is not None and tl.type == "identifier" and p.text_of(tl) not in PY_TAILS:
            return None
    raw = p.text_of(fn) or ""
    subj = "".join(raw.split()) if (" " in raw or "\n" in raw or "\t" in raw or "\r" in raw) else raw
    exempt = kind == "variable_declarator" and _is_exempt_destructure(p, n)
    if exempt or (kind in JS_ENV and "process.env" not in subj):
        return None
    if kind == "call" and bnd[0] is None:
        bnd[0] = import_bindings(p)
    qual = qualified_callee(subj, bnd[0]) if bnd[0] is not None and kind == "call" else None
    targets = (subj, qual) if qual is not None and qual != subj else (subj,)
    hits = (sp[1][m.lastgroup] for t in targets if (m := sp[0].fullmatch(t)) and m.lastgroup is not None)
    return min(hits, key=lambda h: h[0], default=(0, None))[1]


def check_import_time_work(parsed: ParsedFile) -> list[Finding]:
    pats = PATTERNS.get(parsed.language)
    if pats is None or parsed.is_test or parsed.text.startswith("#!") or ENTRYPOINT_PATH.fullmatch(parsed.path):
        return []
    py, bt, text = parsed.language == "python", parsed.nodes_by_type, parsed.text
    skip = {"attribute"} if py and "environ" not in text else set[str]()
    skip |= JS_ENV if not py and ("process" not in text or "env" not in text) else set()
    skip |= {"expression_statement", "import_statement"} if not py and "dotenv" not in text else set()
    if not (active := {k: v for k, v in pats.items() if k in bt and k not in skip}):
        return []
    skips, guard = _skips(bt, py=py), ("__main__" if py else "module") in text
    flt = py and "aliased_import" not in bt and not ("logging" in text and "config" in text)
    bnd: list[dict[str, str] | None] = [None]
    hits = [
        (n.start_byte, line_of(n), w)
        for k, sp in active.items()
        for n in _outside(bt[k], skips)
        if (w := _match(parsed, n, sp, bnd, flt=flt)) is not None and _is_eager(parsed, n, py=py, guard=guard)
    ]
    findings: dict[int, Finding] = {}
    for _, line, (kind, sev) in sorted(hits, key=lambda item: item[0]):
        if line not in findings:
            pre = parsed.lines[line - 1].strip()[:PREVIEW_LENGTH]
            msg = f"{kind} at import time ('{pre}'); move it into a function the entrypoint calls"
            findings[line] = Finding(parsed.path, line, CHECK_ID, sev, msg)
    return list(findings.values())


CHECK = FileCheck(CHECK_ID, "Import-Time External Work", SUMMARY, check_import_time_work)
