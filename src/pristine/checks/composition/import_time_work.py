import re
from collections.abc import Iterator
from itertools import groupby

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.nodes import FUNCTION_KINDS
from pristine.syntax.parsing import ParsedFile, compact_text, line_of, node_text
from pristine.syntax.python_calls import import_bindings, qualified_callee

type WorkSpec = tuple[str, Severity]
type CompiledTable = dict[str, tuple[tuple[re.Pattern[str], WorkSpec], ...]]

CHECK_ID = "DEP-5"
PREVIEW_LENGTH = 60
ENTRYPOINT_PATH = re.compile(
    r"(.*/)?((__main__|manage|setup|noxfile|tasks|(alembic|migrations)/env)\.py|[^/]+\.config\.\w+|(scripts|bin|examples)/.+)"
)
MAIN_GUARD = re.compile(r"\(?(__name__==['\"]__main__['\"]|['\"]__main__['\"]==__name__|require\.main===module)\)?")
SUBJECT_FIELDS = {"call": "function", "call_expression": "function", "new_expression": "constructor"}
STOP_KINDS = FUNCTION_KINDS | frozenset(
    ["class_definition", "class_declaration", "abstract_class_declaration", "class", "decorator", "generator_function"]
)
SCRIPT_CLASS_KINDS = frozenset(["class_declaration", "abstract_class_declaration", "class"])
SCRIPT_FIELD_KINDS = frozenset({"public_field_definition", "field_definition"})
SCRIPT_MEMBER_KINDS = SCRIPT_FIELD_KINDS | {"method_definition"}
PYTHON_EAGER_FIELDS = {
    "assignment": ("left", "right"),
    "class_definition": ("superclasses", "body"),
    **dict.fromkeys(("function_definition", "lambda"), ("parameters",)),
    **dict.fromkeys(("default_parameter", "typed_default_parameter"), ("value",)),
    "typed_parameter": (),
}
ENVIRONMENT: WorkSpec = ("environment read", Severity.ERROR)
FILE_ACCESS: WorkSpec = ("file access", Severity.ERROR)
NETWORK: WorkSpec = ("network call or client construction", Severity.ERROR)
PROCESS: WorkSpec = ("thread or process start", Severity.ERROR)
SIGNAL: WorkSpec = ("signal handler registration", Severity.ERROR)
OUTPUT: WorkSpec = ("output or logging", Severity.WARNING)
DOTENV: WorkSpec = ("dotenv loading", Severity.ERROR)
ASYNC_PRIMITIVE: WorkSpec = ("asyncio primitive construction", Severity.ERROR)
SUMMARY = (
    "Known env, file, network, process, signal, dotenv, asyncio primitive, and output work in eager module "
    "expressions. Python eager class expressions and JS/TS static fields, blocks and computed names are included. "
    "Main guards, tests and recognized entrypoints are exempt."
)


def _compile_group(specs: tuple[tuple[str, WorkSpec], ...]) -> tuple[tuple[re.Pattern[str], WorkSpec], ...]:
    return tuple(
        (re.compile("|".join(f"(?:{p})" for p, _ in grp)), w) for w, grp in groupby(specs, key=lambda item: item[1])
    )


PYTHON_PATTERNS: CompiledTable = {
    k: _compile_group(v)
    for k, v in {
        "attribute": ((r"os\.environ", ENVIRONMENT),),
        "call": (
            (r"(os\.)?getenv", ENVIRONMENT),
            (r"(io\.|codecs\.)?open|os\.(makedirs|mkdir|listdir|scandir|remove|unlink)", FILE_ACCESS),
            (r".+\.(read_text|read_bytes|write_text|write_bytes|mkdir|touch)", FILE_ACCESS),
            (r"(requests|httpx)\.(get|post|put|patch|delete|head|request|Session|(Async)?Client)", NETWORK),
            (r"boto3\.(client|resource|Session)|(redis\.)?(Strict)?Redis(\.from_url)?", NETWORK),
            (r"(sqlalchemy\.)?create_(async_)?engine|(pymongo\.)?MongoClient|AsyncIOMotorClient", NETWORK),
            (r"(psycopg2?|sqlite3|pymysql|asyncpg)\.connect|(urllib\.request\.)?urlopen", NETWORK),
            (r"(openai\.)?(Async)?OpenAI|(anthropic\.)?(Async)?Anthropic|(mistralai\.)?Mistral", NETWORK),
            (r"redis\.from_url|QdrantClient|socket\.(socket|create_connection)", NETWORK),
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
SCRIPT_PATTERNS: CompiledTable = {
    k: _compile_group(v)
    for k, v in {
        "member_expression": ((r"process\.env\.(?!NEXT_PUBLIC_|NODE_ENV\b)\w+", ENVIRONMENT),),
        "subscript_expression": ((r"process\.env\[.+\]", ENVIRONMENT),),
        "variable_declarator": ((r"\{.*\}=process\.env", ENVIRONMENT),),
        "call_expression": (
            (r"(fs|fsp|fs\.promises)\.\w+", FILE_ACCESS),
            (r"(readFile|writeFile|appendFile|exists|mkdir|readdir|stat)Sync", FILE_ACCESS),
            (r"fetch|axios\.(get|post|put|patch|delete|request)|mongoose\.connect", NETWORK),
            (r"(\w+\.)?createClient|createPool", NETWORK),
            (r"(child_process\.)?(exec|spawn|execFile)(Sync)?", PROCESS),
            (r"process\.(on|once)", SIGNAL),
            (r"console\.\w+", OUTPUT),
            (r"dotenv\.config|require\(['\"]dotenv['\"]\)\.config", DOTENV),
        ),
        "new_expression": (
            (r"PrismaClient|I?Redis|Pool|MongoClient|OpenAI|Anthropic|Mistral|Sequelize", NETWORK),
            (r"Stripe|WebSocket|(S3|DynamoDB|SQS|SNS|SecretsManager|Lambda)Client", NETWORK),
            (r"Worker", PROCESS),
        ),
        "expression_statement": ((r"require\(['\"]dotenv/config['\"]\);?", DOTENV),),
        "import_statement": ((r"import['\"]dotenv/config['\"];?", DOTENV),),
    }.items()
}
PATTERNS_BY_LANGUAGE = {"python": PYTHON_PATTERNS} | dict.fromkeys(SCRIPT_LANGUAGES, SCRIPT_PATTERNS)


def _eager_script_children(node: Node) -> list[Node] | None:
    if node.type in SCRIPT_CLASS_KINDS:
        return [c for c in node.named_children if c.type in {"class_heritage", "class_body", "decorator"}]
    if node.type not in SCRIPT_MEMBER_KINDS:
        return None
    name, value = node.child_by_field_name("name"), node.child_by_field_name("value")
    children = [name] if name is not None and name.type == "computed_property_name" else []
    children.extend(c for c in node.named_children if c.type == "decorator")
    if node.type in SCRIPT_FIELD_KINDS and any(c.type == "static" for c in node.children) and value is not None:
        children.append(value)
    return children


def _is_exempt_env_destructure(node: Node) -> bool:
    pattern = node.child_by_field_name("name")
    if pattern is None or pattern.type != "object_pattern" or not pattern.named_children:
        return False
    fields = {"object_assignment_pattern": "left", "pair_pattern": "key"}
    keys = [
        node_text(c.child_by_field_name(fields[c.type]))
        if c.type in fields
        else (node_text(c) if c.type == "shorthand_property_identifier_pattern" else None)
        for c in pattern.named_children
    ]
    return all(key is not None and (key == "NODE_ENV" or key.startswith("NEXT_PUBLIC_")) for key in keys)


def import_time_children(node: Node, language: str) -> list[Node]:
    if language in SCRIPT_LANGUAGES and (children := _eager_script_children(node)) is not None:
        return children
    if language == "python" and node.type == "generator_expression":
        first = next((child for child in node.named_children if child.type == "for_in_clause"), None)
        iterable = None if first is None else first.child_by_field_name("right")
        return [] if iterable is None else [iterable]
    if language == "python" and (fields := PYTHON_EAGER_FIELDS.get(node.type)) is not None:
        return [child for field in fields if (child := node.child_by_field_name(field)) is not None]
    if language == "python" and node.type == "decorator":
        return node.named_children
    return [] if node.type in STOP_KINDS else node.named_children


def import_time_nodes(root: Node, language: str) -> Iterator[Node]:
    pending = list(reversed(root.named_children))
    while pending:
        node = pending.pop()
        if node.type == "if_statement" and MAIN_GUARD.fullmatch(compact_text(node.child_by_field_name("condition"))):
            pending.extend(reversed(node.children_by_field_name("alternative")))
            continue
        yield node
        pending.extend(reversed(import_time_children(node, language)))


def _match_work(
    node: Node, candidates: tuple[tuple[re.Pattern[str], WorkSpec], ...], bindings: dict[str, str] | None
) -> WorkSpec | None:
    if node.type == "variable_declarator" and _is_exempt_env_destructure(node):
        return None
    subject_field = SUBJECT_FIELDS.get(node.type)
    subject = compact_text(node if subject_field is None else node.child_by_field_name(subject_field))
    qualified = (
        qualified_callee(subject, bindings) if bindings is not None and bindings and node.type == "call" else None
    )
    targets = (subject, qualified) if qualified is not None and qualified != subject else (subject,)
    return next((spec for pattern, spec in candidates if any(pattern.fullmatch(t) for t in targets)), None)


def check_import_time_work(parsed: ParsedFile) -> list[Finding]:
    language_patterns = PATTERNS_BY_LANGUAGE.get(parsed.language)
    if (
        language_patterns is None
        or parsed.is_test
        or parsed.text.startswith("#!")
        or ENTRYPOINT_PATH.fullmatch(parsed.path)
    ):
        return []
    is_python, bindings, findings = parsed.language == "python", None, dict[int, Finding]()
    for node in import_time_nodes(parsed.root, parsed.language):
        if (candidates := language_patterns.get(node.type)) is None:
            continue
        if is_python and node.type == "call" and bindings is None:
            bindings = import_bindings(parsed)
        if (work := _match_work(node, candidates, bindings)) is not None and (line := line_of(node)) not in findings:
            preview = parsed.lines[line - 1].strip()[:PREVIEW_LENGTH]
            msg = f"{work[0]} at import time ('{preview}'); move it into a function the entrypoint calls"
            findings[line] = Finding(parsed.path, line, CHECK_ID, work[1], msg)
    return list(findings.values())


CHECK = FileCheck(CHECK_ID, "Import-Time External Work", SUMMARY, check_import_time_work)
