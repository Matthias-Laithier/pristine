use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use crate::reports::findings::Severity;

pub(super) const CHECK_ID: &str = "DEP-5";
pub(super) const PY_KINDS: &[&str] = &["attribute", "call"];
pub(super) const JS_KINDS: &[&str] = &[
    "member_expression",
    "subscript_expression",
    "variable_declarator",
    "call_expression",
    "new_expression",
    "expression_statement",
    "import_statement",
];
pub(super) const PREVIEW_LENGTH: usize = 60;
const ENV: WorkSpec = work("environment read", Severity::Error);
const FILE_ACCESS: WorkSpec = work("file access", Severity::Error);
pub(super) const NETWORK: WorkSpec = work("network call or client construction", Severity::Error);
pub(super) const PROCESS: WorkSpec = work("thread or process start", Severity::Error);
const SIGNAL: WorkSpec = work("signal handler registration", Severity::Error);
const OUTPUT: WorkSpec = work("output or logging", Severity::Warning);
const DOTENV: WorkSpec = work("dotenv loading", Severity::Error);
const ASYNC_PRIM: WorkSpec = work("asyncio primitive construction", Severity::Error);
const PN: &str = concat!(
    r"(requests|httpx)\.(get|post|put|patch|delete|head|request|Session|(Async)?Client)|boto3\.(client|resource|Session)|(redis\.)?(Strict)?Redis(\.from_url)?|redis\.from_url|(sqlalchemy\.)?create_(async_)?engine|(pymongo\.)?MongoClient|AsyncIOMotorClient|",
    r"(psycopg2?|sqlite3|pymysql|asyncpg)\.connect|(urllib\.request\.)?urlopen|(openai\.)?(Async)?OpenAI|(anthropic\.)?(Async)?Anthropic|(mistralai\.)?Mistral|QdrantClient|socket\.(socket|create_connection)"
);
const PF: &str = r"(io\.|codecs\.)?open|os\.(makedirs|mkdir|listdir|scandir|remove|unlink)|.+?\.(read_text|read_bytes|write_text|write_bytes|mkdir|touch)";
const PP: &str = r"subprocess\.(run|call|check_call|check_output|Popen)|os\.(system|popen|fork)|.*(Thread|Process|Timer)\(.*\)\.start";
const PO: &str = r"print|pprint|sys\.(stdout|stderr)\.write|logging\.(basicConfig|config\.\w+)|(logging|logger|log|LOGGER)\.(debug|info|warning|error|exception|critical)";
const JW: &str = r"PrismaClient|I?Redis|Pool|MongoClient|OpenAI|Anthropic|Mistral|Sequelize|Stripe|WebSocket|(S3|DynamoDB|SQS|SNS|SecretsManager|Lambda)Client";
const PY_CALL_PATTERNS: &[(&str, WorkSpec)] = &[
    (r"(os\.)?getenv", ENV),
    (PF, FILE_ACCESS),
    (PN, NETWORK),
    (PP, PROCESS),
    (r"signal\.signal", SIGNAL),
    (PO, OUTPUT),
    (r"(dotenv\.)?(load_dotenv|dotenv_values)", DOTENV),
    (
        r"asyncio\.(Lock|Semaphore|BoundedSemaphore|Event|Queue|Condition)",
        ASYNC_PRIM,
    ),
];
const JS_CALL_PATTERNS: &[(&str, WorkSpec)] = &[
    (
        r"(fs|fsp|fs\.promises)\.\w+|(readFile|writeFile|appendFile|exists|mkdir|readdir|stat)Sync",
        FILE_ACCESS,
    ),
    (
        r"fetch|axios\.(get|post|put|patch|delete|request)|mongoose\.connect|(\w+\.)?createClient|createPool",
        NETWORK,
    ),
    (r"(child_process\.)?(exec|spawn|execFile)(Sync)?", PROCESS),
    (r"process\.(on|once)", SIGNAL),
    (r"console\.\w+", OUTPUT),
    (r#"dotenv\.config|require\(['\"]dotenv['\"]\)\.config"#, DOTENV),
];
const JS_NEW_PATTERNS: &[(&str, WorkSpec)] = &[(JW, NETWORK), (r"Worker", PROCESS)];
const PY_TAILS_TEXT: &str = concat!(
    "Anthropic Async AsyncAnthropic AsyncClient AsyncIOMotorClient AsyncOpenAI BoundedSemaphore Client Condition Event LOGGER Lock Mistral MongoClient ",
    "OpenAI Popen Process QdrantClient Queue Redis Semaphore Session Strict StrictRedis Thread Timer anthropic async_ ",
    "asyncio asyncpg basicConfig boto3 call check_call check_output client codecs config connect create_ create_async_engine create_connection ",
    "create_engine critical debug delete dotenv dotenv_values engine error exception fork from_url g0 g1 g2 ",
    "g3 g4 g5 g6 g7 get getenv head httpx info io listdir load_dotenv log ",
    "logger logging makedirs mistralai mkdir open openai os patch popen post pprint print psycopg2 ",
    "put pymongo pymysql read_bytes read_text redis remove request requests resource run scandir signal socket ",
    "sqlalchemy sqlite3 start stderr stdout subprocess sys system touch unlink urllib urlopen warning write ",
    "write_bytes write_text"
);

pub(super) static PY_CALL: LazyLock<Vec<PatternSpec>> = LazyLock::new(|| compile(PY_CALL_PATTERNS));
pub(super) static JS_CALL: LazyLock<Vec<PatternSpec>> = LazyLock::new(|| compile(JS_CALL_PATTERNS));
pub(super) static JS_NEW: LazyLock<Vec<PatternSpec>> = LazyLock::new(|| compile(JS_NEW_PATTERNS));
pub(super) static PY_ATTRIBUTE: LazyLock<Vec<PatternSpec>> = LazyLock::new(|| compile(&[(r"os\.environ", ENV)]));
pub(super) static JS_MEMBER: LazyLock<Vec<PatternSpec>> = LazyLock::new(|| compile(&[(r"process\.env\.\w+", ENV)]));
pub(super) static JS_SUBSCRIPT: LazyLock<Vec<PatternSpec>> = LazyLock::new(|| compile(&[(r"process\.env\[.+\]", ENV)]));
pub(super) static JS_VARIABLE: LazyLock<Vec<PatternSpec>> = LazyLock::new(|| compile(&[(r"\{.*\}=process\.env", ENV)]));
pub(super) static JS_EXPRESSION: LazyLock<Vec<PatternSpec>> =
    LazyLock::new(|| compile(&[(r#"require\(['\"]dotenv/config['\"]\);?"#, DOTENV)]));
pub(super) static JS_IMPORT: LazyLock<Vec<PatternSpec>> =
    LazyLock::new(|| compile(&[(r#"import['\"]dotenv/config['\"];?"#, DOTENV)]));
pub(super) static ENTRYPOINT_PATH: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"\A(?:.*/)?((__main__|manage|setup|noxfile|tasks|(alembic|migrations)/env)\.py|[^/]+\.config\.\w+|(scripts|bin|examples)/.+)\z").ok()
});
pub(super) static MAIN_GUARD: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"\A\(?(__name__==['\"]__main__['\"]|['\"]__main__['\"]==__name__|require\.main===module)\)?\z"#).ok()
});
pub(super) static PY_TAILS: LazyLock<HashSet<&'static str>> =
    LazyLock::new(|| PY_TAILS_TEXT.split_whitespace().collect());

#[derive(Clone, Copy)]
pub(super) struct WorkSpec {
    pub(super) kind: &'static str,
    pub(super) severity: Severity,
}

pub(super) struct PatternSpec {
    pub(super) regex: Option<Regex>,
    pub(super) work: WorkSpec,
}

const fn work(kind: &'static str, severity: Severity) -> WorkSpec {
    WorkSpec { kind, severity }
}

fn compile(specs: &[(&str, WorkSpec)]) -> Vec<PatternSpec> {
    specs
        .iter()
        .map(|(pattern, work)| PatternSpec {
            regex: Regex::new(&format!(r"\A(?:{pattern})\z")).ok(),
            work: *work,
        })
        .collect()
}
