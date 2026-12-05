import re
from collections.abc import Iterator
from itertools import groupby

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, line_of
from pristine.syntax.python_calls import import_bindings, qualified_callee

type WorkSpec = tuple[str, Severity]
type CompiledSpec = tuple[re.Pattern[str], dict[str, tuple[int, WorkSpec]]]

CHECK_ID, PREVIEW_LENGTH = "DEP-5", 60
ENTRYPOINT_PATH = re.compile(
    r"(.*/)?((__main__|manage|setup|noxfile|tasks|(alembic|migrations)/env)\.py|[^/]+\.config\.\w+|(scripts|bin|examples)/.+)"
)
MAIN_GUARD = re.compile(r"\(?(__name__==['\"]__main__['\"]|['\"]__main__['\"]==__name__|require\.main===module)\)?")
SUBJECT_FIELDS = {"call": "function", "call_expression": "function", "new_expression": "constructor"}
SCRIPT_CLASS_KINDS = frozenset({"class_declaration", "abstract_class_declaration", "class"})
SCRIPT_FIELD_KINDS = frozenset({"public_field_definition", "field_definition"})
SCRIPT_SPECIAL = SCRIPT_CLASS_KINDS | SCRIPT_FIELD_KINDS | {"method_definition"}
PYTHON_STOP = frozenset({"import_statement", "import_from_statement", "typed_parameter", "comment"})
PYTHON_SPECIAL = frozenset({"assignment", "class_definition", "function_definition", "lambda", "generator_expression"})
SCRIPT_STOP = (
    (FUNCTION_KINDS - {"method_definition"})
    | {"decorator", "generator_function", "import_statement", "comment"}
    | {"interface_declaration", "type_alias_declaration"}
)
SCRIPT_ENV_KINDS = frozenset({"member_expression", "subscript_expression", "variable_declarator"})
ENVIRONMENT, FILE_ACCESS = ("environment read", Severity.ERROR), ("file access", Severity.ERROR)
NETWORK, PROCESS = ("network call or client construction", Severity.ERROR), ("thread or process start", Severity.ERROR)
SIGNAL, OUTPUT = ("signal handler registration", Severity.ERROR), ("output or logging", Severity.WARNING)
DOTENV, ASYNC_PRIMITIVE = ("dotenv loading", Severity.ERROR), ("asyncio primitive construction", Severity.ERROR)
SUMMARY = (
    "Known env, file, network, process, signal, dotenv, asyncio primitive, and output work in eager module expressions."
    " Python eager class expressions and JS/TS static fields, blocks and computed names are included."
    " Main guards, tests and recognized entrypoints are exempt."
)


def _compile_group(specs: tuple[tuple[str, WorkSpec], ...]) -> CompiledSpec:
    grps = [(f"g{i}", "|".join(f"(?:{p})" for p, _ in g), w) for i, (w, g) in enumerate(groupby(specs, lambda x: x[1]))]
    return re.compile("|".join(f"(?P<{n}>{p})" for n, p, _ in grps)), {n: (i, w) for i, (n, _, w) in enumerate(grps)}


PYTHON_PATTERNS: dict[str, CompiledSpec] = {
    k: _compile_group(v)
    for k, v in {
        "attribute": ((r"os\.environ", ENVIRONMENT),),
        "call": (
            (r"(os\.)?getenv", ENVIRONMENT),
            (r"(io\.|codecs\.)?open|os\.(makedirs|mkdir|listdir|scandir|remove|unlink)", FILE_ACCESS),
            (r".+\.(read_text|read_bytes|write_text|write_bytes|mkdir|touch)", FILE_ACCESS),
            (r"(requests|httpx)\.(get|post|put|patch|delete|head|request|Session|(Async)?Client)", NETWORK),
            (r"boto3\.(client|resource|Session)|(redis\.)?(Strict)?Redis(\.from_url)?|redis\.from_url", NETWORK),
            (r"(sqlalchemy\.)?create_(async_)?engine|(pymongo\.)?MongoClient|AsyncIOMotorClient", NETWORK),
            (r"(psycopg2?|sqlite3|pymysql|asyncpg)\.connect|(urllib\.request\.)?urlopen", NETWORK),
            (r"(openai\.)?(Async)?OpenAI|(anthropic\.)?(Async)?Anthropic|(mistralai\.)?Mistral|QdrantClient", NETWORK),
            (r"socket\.(socket|create_connection)", NETWORK),
            (r"subprocess\.(run|call|check_call|check_output|Popen)|os\.(system|popen|fork)", PROCESS),
            (r".*(Thread|Process|Timer)\(.*\)\.start", PROCESS),
            (r"signal\.signal", SIGNAL),
            (r"print|pprint|sys\.(stdout|stderr)\.write|logging\.(basicConfig|config\.\w+)", OUTPUT),
            (r"(logging|logger|log|LOGGER)\.(debug|info|warning|error|exception|critical)", OUTPUT),
            (r"(dotenv\.)?(load_dotenv|dotenv_values)", DOTENV),
            (r"asyncio\.(Lock|Semaphore|BoundedSemaphore|Event|Queue|Condition)", ASYNC_PRIMITIVE),
        ),
    }.items()
}
SCRIPT_PATTERNS: dict[str, CompiledSpec] = {
    k: _compile_group(v)
    for k, v in {
        "member_expression": ((r"process\.env\.(?!NEXT_PUBLIC_|NODE_ENV\b)\w+", ENVIRONMENT),),
        "subscript_expression": ((r"process\.env\[.+\]", ENVIRONMENT),),
        "variable_declarator": ((r"\{.*\}=process\.env", ENVIRONMENT),),
        "call_expression": (
            (r"(fs|fsp|fs\.promises)\.\w+|(readFile|writeFile|appendFile|exists|mkdir|readdir|stat)Sync", FILE_ACCESS),
            (
                r"fetch|axios\.(get|post|put|patch|delete|request)|mongoose\.connect|(\w+\.)?createClient|createPool",
                NETWORK,
            ),
            (r"(child_process\.)?(exec|spawn|execFile)(Sync)?", PROCESS),
            (r"process\.(on|once)", SIGNAL),
            (r"console\.\w+", OUTPUT),
            (r"dotenv\.config|require\(['\"]dotenv['\"]\)\.config", DOTENV),
        ),
        "new_expression": (
            (r"PrismaClient|I?Redis|Pool|MongoClient|OpenAI|Anthropic|Mistral|Sequelize|Stripe|WebSocket", NETWORK),
            (r"(S3|DynamoDB|SQS|SNS|SecretsManager|Lambda)Client", NETWORK),
            (r"Worker", PROCESS),
        ),
        "expression_statement": ((r"require\(['\"]dotenv/config['\"]\);?", DOTENV),),
        "import_statement": ((r"import['\"]dotenv/config['\"];?", DOTENV),),
    }.items()
}
PATTERNS_BY_LANGUAGE = {"python": PYTHON_PATTERNS} | dict.fromkeys(SCRIPT_LANGUAGES, SCRIPT_PATTERNS)


def _compact_of(parsed: ParsedFile, node: Node | None) -> str:
    text = parsed.text_of(node) or ""
    return "".join(text.split()) if (" " in text or "\n" in text or "\t" in text or "\r" in text) else text


def _special_script(node: Node) -> list[Node]:
    if node.type in SCRIPT_CLASS_KINDS:
        return [c for c in node.named_children if c.type in {"class_heritage", "class_body", "decorator"}]
    name, value = node.child_by_field_name("name"), node.child_by_field_name("value")
    kids = [name] if name is not None and name.type == "computed_property_name" else []
    kids.extend(c for c in node.named_children if c.type == "decorator")
    if node.type in SCRIPT_FIELD_KINDS and any(c.type == "static" for c in node.children) and value is not None:
        kids.append(value)
    return kids


def _special_python(node: Node) -> list[Node]:
    if node.type == "assignment":
        return [c for f in ("left", "right") if (c := node.child_by_field_name(f)) and c.type != "identifier"]
    if node.type == "class_definition":
        return [c for f in ("superclasses", "body") if (c := node.child_by_field_name(f)) is not None]
    if node.type in {"function_definition", "lambda"}:
        if (ps := node.child_by_field_name("parameters")) is None:
            return []
        return [v for c in ps.named_children if "default_" in c.type and (v := c.child_by_field_name("value"))]
    first = next((c for c in node.named_children if c.type == "for_in_clause"), None)
    return [] if first is None or (it := first.child_by_field_name("right")) is None else [it]


def _is_exempt_destructure(parsed: ParsedFile, node: Node) -> bool:
    pat = node.child_by_field_name("name")
    if pat is None or pat.type != "object_pattern" or not (kids := pat.named_children):
        return False
    sh, flds = "shorthand_property_identifier_pattern", {"object_assignment_pattern": "left", "pair_pattern": "key"}
    ns = [c.child_by_field_name(flds[c.type]) if c.type in flds else c if c.type == sh else None for c in kids]
    return all((k := parsed.text_of(n)) is not None and (k == "NODE_ENV" or k.startswith("NEXT_PUBLIC_")) for n in ns)


def _iter_eager(p: ParsedFile, act: dict[str, CompiledSpec], *, py: bool) -> Iterator[tuple[Node, CompiledSpec]]:
    stop, special = (PYTHON_STOP, PYTHON_SPECIAL) if py else (SCRIPT_STOP, SCRIPT_SPECIAL)
    fn, guard = _special_python if py else _special_script, ("__main__" if py else "module") in p.text
    pending = list(reversed(p.root.named_children))
    while pending:
        node = pending.pop()
        kind = node.type
        cond = node.child_by_field_name("condition") if guard and kind == "if_statement" else None
        if cond is not None and MAIN_GUARD.fullmatch(_compact_of(p, cond)):
            pending.extend(reversed(node.children_by_field_name("alternative")))
            continue
        if (spec := act.get(kind)) is not None:
            yield node, spec
        if kind in stop or not (count := node.named_child_count):
            continue
        if count == 1 and kind not in special and (child := node.named_child(0)) is not None:
            pending.append(child)
        else:
            pending.extend(reversed(fn(node) if kind in special else node.named_children))


def _match_work(p: ParsedFile, node: Node, compiled: CompiledSpec, binds: dict[str, str] | None) -> WorkSpec | None:
    kind = node.type
    if kind == "attribute" and p.text_of(node.child_by_field_name("attribute")) != "environ":
        return None
    subj = _compact_of(p, node if (f := SUBJECT_FIELDS.get(kind)) is None else node.child_by_field_name(f))
    if (kind in SCRIPT_ENV_KINDS and "process.env" not in subj) or (
        kind == "variable_declarator" and _is_exempt_destructure(p, node)
    ):
        return None
    qual = qualified_callee(subj, binds) if binds is not None and kind == "call" else None
    pattern, specs = compiled
    targets = (subj, qual) if qual is not None and qual != subj else (subj,)
    hits = (specs[m.lastgroup] for t in targets if (m := pattern.fullmatch(t)) and m.lastgroup is not None)
    return min(hits, key=lambda hit: hit[0], default=(0, None))[1]


def check_import_time_work(parsed: ParsedFile) -> list[Finding]:
    pats = PATTERNS_BY_LANGUAGE.get(parsed.language)
    if pats is None or parsed.is_test or parsed.text.startswith("#!") or ENTRYPOINT_PATH.fullmatch(parsed.path):
        return []
    py, by_type, text = parsed.language == "python", parsed.nodes_by_type, parsed.text
    no_env = not py and ("process" not in text or "env" not in text)
    skip = ({"attribute"} if py and "environ" not in text else set[str]()) | (SCRIPT_ENV_KINDS if no_env else set())
    if not py and "dotenv" not in text:
        skip |= {"expression_statement", "import_statement"}
    if not (active := {k: v for k, v in pats.items() if k in by_type and k not in skip}):
        return []
    bindings, findings = None, dict[int, Finding]()
    for node, compiled in _iter_eager(parsed, active, py=py):
        if py and node.type == "call" and bindings is None:
            bindings = import_bindings(parsed)
        if (work := _match_work(parsed, node, compiled, bindings)) is None or (line := line_of(node)) in findings:
            continue
        msg = f"{work[0]} at import time ('{parsed.lines[line - 1].strip()[:PREVIEW_LENGTH]}'); move it into a function the entrypoint calls"
        findings[line] = Finding(parsed.path, line, CHECK_ID, work[1], msg)
    return list(findings.values())


CHECK = FileCheck(CHECK_ID, "Import-Time External Work", SUMMARY, check_import_time_work)
