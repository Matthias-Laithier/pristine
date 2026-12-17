use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::compact_str;
use crate::syntax::python_calls::{import_bindings, qualified_callee};
use crate::syntax::{Language, ParsedFile, children_by_field, line_of, named_children};

const CHECK_ID: &str = "DEP-5";
const PREVIEW_LENGTH: usize = 60;
const SUMMARY: &str = "Known env, file, network, process, signal, dotenv, asyncio primitive, and output work in eager module expressions. Python eager class expressions and JS/TS static fields, blocks and computed names are included. Main guards, tests and recognized entrypoints are exempt.";

#[derive(Clone, Copy)]
struct WorkSpec {
    kind: &'static str,
    severity: Severity,
}

struct PatternSpec {
    index: usize,
    regex: Regex,
    work: WorkSpec,
}

type CompiledSpec = Vec<PatternSpec>;

const ENV: WorkSpec = WorkSpec {
    kind: "environment read",
    severity: Severity::Error,
};
const FILE_ACCESS: WorkSpec = WorkSpec {
    kind: "file access",
    severity: Severity::Error,
};
const NETWORK: WorkSpec = WorkSpec {
    kind: "network call or client construction",
    severity: Severity::Error,
};
const PROCESS: WorkSpec = WorkSpec {
    kind: "thread or process start",
    severity: Severity::Error,
};
const SIGNAL: WorkSpec = WorkSpec {
    kind: "signal handler registration",
    severity: Severity::Error,
};
const OUTPUT: WorkSpec = WorkSpec {
    kind: "output or logging",
    severity: Severity::Warning,
};
const DOTENV: WorkSpec = WorkSpec {
    kind: "dotenv loading",
    severity: Severity::Error,
};
const ASYNC_PRIM: WorkSpec = WorkSpec {
    kind: "asyncio primitive construction",
    severity: Severity::Error,
};

const PN: &str = r"(requests|httpx)\.(get|post|put|patch|delete|head|request|Session|(Async)?Client)|boto3\.(client|resource|Session)|(redis\.)?(Strict)?Redis(\.from_url)?|redis\.from_url|(sqlalchemy\.)?create_(async_)?engine|(pymongo\.)?MongoClient|AsyncIOMotorClient|(psycopg2?|sqlite3|pymysql|asyncpg)\.connect|(urllib\.request\.)?urlopen|(openai\.)?(Async)?OpenAI|(anthropic\.)?(Async)?Anthropic|(mistralai\.)?Mistral|QdrantClient|socket\.(socket|create_connection)";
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

fn compile(specs: &[(&str, WorkSpec)]) -> CompiledSpec {
    specs
        .iter()
        .enumerate()
        .map(|(index, (pattern, work))| PatternSpec {
            index,
            regex: Regex::new(&format!(r"\A(?:{pattern})\z")).expect("valid import-time work regex"),
            work: *work,
        })
        .collect()
}

static PY_CALL: LazyLock<CompiledSpec> = LazyLock::new(|| compile(PY_CALL_PATTERNS));
static JS_CALL: LazyLock<CompiledSpec> = LazyLock::new(|| compile(JS_CALL_PATTERNS));
static JS_NEW: LazyLock<CompiledSpec> = LazyLock::new(|| compile(JS_NEW_PATTERNS));
static PY_ATTRIBUTE: LazyLock<CompiledSpec> = LazyLock::new(|| compile(&[(r"os\.environ", ENV)]));
static JS_MEMBER: LazyLock<CompiledSpec> = LazyLock::new(|| compile(&[(r"process\.env\.\w+", ENV)]));
static JS_SUBSCRIPT: LazyLock<CompiledSpec> = LazyLock::new(|| compile(&[(r"process\.env\[.+\]", ENV)]));
static JS_VARIABLE: LazyLock<CompiledSpec> = LazyLock::new(|| compile(&[(r"\{.*\}=process\.env", ENV)]));
static JS_EXPRESSION: LazyLock<CompiledSpec> =
    LazyLock::new(|| compile(&[(r#"require\(['\"]dotenv/config['\"]\);?"#, DOTENV)]));
static JS_IMPORT: LazyLock<CompiledSpec> = LazyLock::new(|| compile(&[(r#"import['\"]dotenv/config['\"];?"#, DOTENV)]));
static ENTRYPOINT_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A(?:.*/)?((__main__|manage|setup|noxfile|tasks|(alembic|migrations)/env)\.py|[^/]+\.config\.\w+|(scripts|bin|examples)/.+)\z")
        .expect("valid entrypoint path regex")
});
static MAIN_GUARD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\A\(?(__name__==['\"]__main__['\"]|['\"]__main__['\"]==__name__|require\.main===module)\)?\z"#)
        .expect("valid main guard regex")
});
static IDENTIFIER_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z_]\w+").expect("valid identifier word regex"));
static PY_TAILS: LazyLock<HashSet<String>> = LazyLock::new(|| {
    let mut tails = HashSet::new();
    for (pattern, _) in PY_CALL_PATTERNS {
        for found in IDENTIFIER_WORD.find_iter(pattern) {
            tails.insert(found.as_str().to_string());
        }
    }
    for index in 0..PY_CALL_PATTERNS.len() {
        tails.insert(format!("g{index}"));
    }
    for tail in [
        "AsyncClient",
        "StrictRedis",
        "create_engine",
        "create_async_engine",
        "AsyncOpenAI",
        "AsyncAnthropic",
    ] {
        tails.insert(tail.to_string());
    }
    tails
});

fn subject_field(kind: &str) -> Option<&'static str> {
    match kind {
        "call" | "call_expression" => Some("function"),
        "new_expression" => Some("constructor"),
        _ => None,
    }
}

fn is_js_env(kind: &str) -> bool {
    matches!(
        kind,
        "member_expression" | "subscript_expression" | "variable_declarator"
    )
}

fn is_js_class(kind: &str) -> bool {
    matches!(kind, "class_declaration" | "abstract_class_declaration" | "class")
}

fn is_js_field(kind: &str) -> bool {
    matches!(kind, "public_field_definition" | "field_definition")
}

fn is_python_stop(kind: &str) -> bool {
    matches!(
        kind,
        "import_statement" | "import_from_statement" | "typed_parameter" | "comment"
    )
}

fn is_javascript_stop(kind: &str) -> bool {
    matches!(
        kind,
        "function_definition"
            | "function_declaration"
            | "generator_function_declaration"
            | "lambda"
            | "arrow_function"
            | "function_expression"
            | "decorator"
            | "generator_function"
            | "import_statement"
            | "comment"
            | "interface_declaration"
            | "type_alias_declaration"
    )
}

fn allows(parent: Node<'_>, child: Node<'_>, node: Node<'_>, python: bool) -> bool {
    let kind = parent.kind();
    if !python {
        if is_js_class(kind) {
            return matches!(child.kind(), "class_heritage" | "class_body" | "decorator");
        }
        let mut allowed = (!is_js_field(kind) && kind != "method_definition") || child.kind() == "decorator";
        allowed |= child.kind() == "computed_property_name" && parent.child_by_field_name("name") == Some(child);
        let static_value = is_js_field(kind) && parent.child_by_field_name("value") == Some(child) && {
            let mut cursor = parent.walk();
            parent.children(&mut cursor).any(|child| child.kind() == "static")
        };
        return allowed || static_value;
    }
    if matches!(kind, "assignment" | "class_definition") {
        let fields: &[&str] = if kind == "assignment" {
            &["left", "right"]
        } else {
            &["superclasses", "body"]
        };
        return fields
            .iter()
            .any(|field| parent.child_by_field_name(field) == Some(child));
    }
    if matches!(kind, "function_definition" | "lambda") {
        let Some(parameters) = parent.child_by_field_name("parameters") else {
            return false;
        };
        return named_children(parameters)
            .into_iter()
            .filter(|child| child.kind().contains("default_"))
            .filter_map(|child| child.child_by_field_name("value"))
            .any(|value| value.start_byte() <= node.start_byte() && node.end_byte() <= value.end_byte());
    }
    if kind != "generator_expression" {
        return true;
    }
    let iterable = named_children(parent)
        .into_iter()
        .find(|child| child.kind() == "for_in_clause")
        .and_then(|clause| clause.child_by_field_name("right"));
    iterable
        .is_some_and(|iterable| iterable.start_byte() <= node.start_byte() && node.end_byte() <= iterable.end_byte())
}

fn is_eager(parsed: &ParsedFile, node: Node<'_>, python: bool, guard: bool) -> bool {
    let mut child = node;
    let mut parent = node.parent();
    while let Some(current) = parent {
        if if python {
            is_python_stop(current.kind())
        } else {
            is_javascript_stop(current.kind())
        } {
            return false;
        }
        let condition = (guard && current.kind() == "if_statement")
            .then(|| current.child_by_field_name("condition"))
            .flatten();
        let main = condition.is_some_and(|condition| MAIN_GUARD.is_match(&parsed.compact_text(Some(condition))));
        if (main && !children_by_field(current, "alternative").contains(&child))
            || !allows(current, child, node, python)
        {
            return false;
        }
        child = current;
        parent = current.parent();
    }
    true
}

fn deferred_ranges(parsed: &ParsedFile, python: bool) -> Vec<(usize, usize)> {
    let nodes = parsed.nodes_of(if python {
        &["function_definition"]
    } else {
        &["method_definition"]
    });
    let mut raw: Vec<(usize, usize)> = nodes
        .into_iter()
        .filter_map(|node| node.child_by_field_name("body"))
        .map(|body| (body.start_byte(), body.end_byte()))
        .collect();
    if !python {
        for kind in [
            "arrow_function",
            "function_declaration",
            "function_expression",
            "generator_function_declaration",
        ] {
            raw.extend(
                parsed
                    .nodes_of(&[kind])
                    .into_iter()
                    .map(|node| (node.start_byte(), node.end_byte())),
            );
        }
        raw.sort();
    }
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in raw {
        if let Some(last) = merged.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    merged
}

fn outside<'a>(nodes: Vec<Node<'a>>, skips: &[(usize, usize)]) -> Vec<Node<'a>> {
    if skips.is_empty() {
        return nodes;
    }
    nodes
        .into_iter()
        .filter(|node| {
            !skips
                .iter()
                .any(|(start, end)| *start <= node.start_byte() && node.start_byte() < *end)
        })
        .collect()
}

fn exempt_destructure(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let Some(pattern) = node.child_by_field_name("name") else {
        return false;
    };
    if pattern.kind() != "object_pattern" || pattern.named_child_count() == 0 {
        return false;
    }
    named_children(pattern).into_iter().all(|child| {
        let name = match child.kind() {
            "shorthand_property_identifier_pattern" => Some(child),
            "object_assignment_pattern" => child.child_by_field_name("left"),
            "pair_pattern" => child.child_by_field_name("key"),
            _ => None,
        };
        name.is_some_and(|name| {
            let text = parsed.node_text(name);
            text == "NODE_ENV" || text.starts_with("NEXT_PUBLIC_")
        })
    })
}

fn node_env_exempt(rest: &str) -> bool {
    rest.strip_prefix("NODE_ENV").is_some_and(|tail| {
        tail.chars()
            .next()
            .is_none_or(|character| character != '_' && !character.is_alphanumeric())
    })
}

fn patterns_for(language: Language, kind: &str) -> Option<&'static [PatternSpec]> {
    match (language, kind) {
        (Language::Python, "attribute") => Some(PY_ATTRIBUTE.as_slice()),
        (Language::Python, "call") => Some(PY_CALL.as_slice()),
        (language, "member_expression") if language.is_script() => Some(JS_MEMBER.as_slice()),
        (language, "subscript_expression") if language.is_script() => Some(JS_SUBSCRIPT.as_slice()),
        (language, "variable_declarator") if language.is_script() => Some(JS_VARIABLE.as_slice()),
        (language, "call_expression") if language.is_script() => Some(JS_CALL.as_slice()),
        (language, "new_expression") if language.is_script() => Some(JS_NEW.as_slice()),
        (language, "expression_statement") if language.is_script() => Some(JS_EXPRESSION.as_slice()),
        (language, "import_statement") if language.is_script() => Some(JS_IMPORT.as_slice()),
        _ => None,
    }
}

fn match_work(
    parsed: &ParsedFile,
    node: Node<'_>,
    specs: &[PatternSpec],
    bindings: &mut Option<HashMap<String, String>>,
    filter_python: bool,
) -> Option<WorkSpec> {
    let kind = node.kind();
    let function = subject_field(kind).map_or(Some(node), |field| node.child_by_field_name(field))?;
    if kind == "attribute"
        && node
            .child_by_field_name("attribute")
            .map(|attribute| parsed.node_text(attribute))
            != Some("environ")
    {
        return None;
    }
    if filter_python && kind == "call" {
        let tail = if function.kind() == "attribute" {
            function.child_by_field_name("attribute").unwrap_or(function)
        } else {
            function
        };
        if tail.kind() == "identifier" && !PY_TAILS.contains(parsed.node_text(tail)) {
            return None;
        }
    }
    let raw = parsed.node_text(function);
    let subject = compact_str(raw);
    if kind == "variable_declarator" && exempt_destructure(parsed, node) {
        return None;
    }
    if is_js_env(kind) && !subject.contains("process.env") {
        return None;
    }
    if kind == "member_expression"
        && let Some(rest) = subject.strip_prefix("process.env.")
        && (rest.starts_with("NEXT_PUBLIC_") || node_env_exempt(rest))
    {
        return None;
    }
    if kind == "call" && bindings.is_none() {
        *bindings = Some(import_bindings(parsed));
    }
    let qualified = if kind == "call" {
        bindings
            .as_ref()
            .and_then(|bindings| qualified_callee(&subject, bindings))
    } else {
        None
    };
    let mut best: Option<(usize, WorkSpec)> = None;
    for target in
        std::iter::once(subject.as_ref()).chain(qualified.as_deref().filter(|qualified| *qualified != subject.as_ref()))
    {
        for pattern in specs {
            if pattern.regex.is_match(target) && best.is_none_or(|(index, _)| pattern.index < index) {
                best = Some((pattern.index, pattern.work));
            }
        }
    }
    best.map(|(_, work)| work)
}

pub fn check_import_time_work(parsed: &ParsedFile) -> Vec<Finding> {
    if !matches!(
        parsed.language,
        Language::Python | Language::TypeScript | Language::Tsx | Language::JavaScript
    ) || parsed.is_test
        || parsed.text.starts_with("#!")
        || ENTRYPOINT_PATH.is_match(&parsed.path)
    {
        return Vec::new();
    }
    let python = parsed.language == Language::Python;
    let kinds: &[&str] = if python {
        &["attribute", "call"]
    } else {
        &[
            "member_expression",
            "subscript_expression",
            "variable_declarator",
            "call_expression",
            "new_expression",
            "expression_statement",
            "import_statement",
        ]
    };
    let active: Vec<&str> = kinds
        .iter()
        .copied()
        .filter(|kind| parsed.has_kind(kind))
        .filter(|kind| {
            if python && *kind == "attribute" {
                parsed.text.contains("environ")
            } else if !python && is_js_env(kind) {
                parsed.text.contains("process") && parsed.text.contains("env")
            } else if !python && matches!(*kind, "expression_statement" | "import_statement") {
                parsed.text.contains("dotenv")
            } else {
                true
            }
        })
        .collect();
    if active.is_empty() {
        return Vec::new();
    }
    let skips = deferred_ranges(parsed, python);
    let guard = if python {
        parsed.text.contains("__main__")
    } else {
        parsed.text.contains("module")
    };
    let filter_python = python
        && !parsed.has_kind("aliased_import")
        && !(parsed.text.contains("logging") && parsed.text.contains("config"));
    let mut bindings = None;
    let mut hits = Vec::new();
    for kind in active {
        let Some(specs) = patterns_for(parsed.language, kind) else {
            continue;
        };
        for node in outside(parsed.nodes_of(&[kind]), &skips) {
            if let Some(work) = match_work(parsed, node, specs, &mut bindings, filter_python)
                && is_eager(parsed, node, python, guard)
            {
                hits.push((node.start_byte(), line_of(node), work));
            }
        }
    }
    hits.sort_by_key(|(start, _, _)| *start);
    let mut findings = Vec::new();
    let mut seen = HashSet::new();
    for (_, line, work) in hits {
        if !seen.insert(line) {
            continue;
        }
        let preview: String = parsed
            .line_str(line)
            .unwrap_or("")
            .trim()
            .chars()
            .take(PREVIEW_LENGTH)
            .collect();
        findings.push(Finding::code(
            parsed.path.clone(),
            line,
            CHECK_ID,
            work.severity,
            format!(
                "{} at import time ('{}'); move it into a function the entrypoint calls",
                work.kind, preview
            ),
        ));
    }
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Import-Time External Work",
    summary: SUMMARY,
    languages: CheckLanguages::All,
    run: check_import_time_work,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn findings(path: &str, source: &str, language: Language) -> Vec<Finding> {
        let parsed = ParsedFile::parse(
            path.to_string(),
            language,
            source.to_string(),
            path.starts_with("tests/") || path.contains(".test.") || path.ends_with("conftest.py"),
        )
        .expect("parse fixture");
        check_import_time_work(&parsed)
    }

    #[test]
    fn reports_python_module_level_work_only() {
        let source = "import logging\nimport os\nimport re\nimport threading\n\nlogger = logging.getLogger(__name__)\nSLUG = re.compile(r\"[a-z]+\")\nAPI_KEY = os.environ[\"PAYMENTS_API_KEY\"]\nTEMPLATE = open(\"invoice.txt\").read()\nprint(\"loading payments\")\nthreading.Thread(target=logger.info).start()\n\n\n@app.get(\"/invoices\")\ndef list_invoices():\n    return os.getenv(\"REGION\")\n\n\nclass Settings:\n    region = os.environ.get(\"REGION\")\n\n\nif __name__ == \"__main__\":\n    print(API_KEY)\n";
        let found = findings("payments.py", source, Language::Python);
        assert_eq!(
            found
                .iter()
                .map(|finding| (finding.line, finding.severity))
                .collect::<Vec<_>>(),
            [
                (8, Severity::Error),
                (9, Severity::Error),
                (10, Severity::Warning),
                (11, Severity::Error),
                (20, Severity::Error),
            ]
        );
        assert_eq!(
            found[0].message,
            "environment read at import time ('API_KEY = os.environ[\"PAYMENTS_API_KEY\"]'); move it into a function the entrypoint calls"
        );
    }

    #[test]
    fn reports_script_static_work_and_exempts_public_env() {
        let source = "import \"dotenv/config\";\nimport { PrismaClient } from \"@prisma/client\";\n\nexport const apiUrl = process.env.API_URL;\nexport const publicUrl = process.env.NEXT_PUBLIC_URL;\nconst prisma = new PrismaClient();\nconsole.log(\"loaded\");\nexport const readKey = () => process.env.API_KEY;\n";
        let found = findings("payments.ts", source, Language::TypeScript);
        assert_eq!(
            found
                .iter()
                .map(|finding| (finding.line, finding.severity))
                .collect::<Vec<_>>(),
            [
                (1, Severity::Error),
                (4, Severity::Error),
                (6, Severity::Error),
                (7, Severity::Warning),
            ]
        );
    }

    #[test]
    fn honors_python_definition_evaluation_and_main_guard_else() {
        let source = "@configure(os.getenv('DECORATOR'))\nclass Settings(base(open('base.txt')), metaclass=configure(os.getenv('META'))):\n    class Region:\n        value = os.getenv('REGION')\n    @configure(open('method.txt'))\n    def load(self, region=os.getenv('DEFAULT')):\n        return open('body.txt')\n";
        let found = findings("payments.py", source, Language::Python);
        assert_eq!(
            found.iter().map(|finding| finding.line).collect::<Vec<_>>(),
            [1, 2, 4, 5, 6]
        );

        let source = "import os\nif __name__ == \"__main__\":\n    os.getenv(\"MAIN_ONLY\")\nelse:\n    VALUE = os.getenv(\"ON_IMPORT\")\n";
        let found = findings("src/mod.py", source, Language::Python);
        assert_eq!(found.iter().map(|finding| finding.line).collect::<Vec<_>>(), [5]);
    }

    #[test]
    fn honors_script_static_fields_and_deferred_initializers() {
        let source = "import fs from \"node:fs\";\nclass Settings {\n    static region = fs.readFileSync(\"region\");\n    region = fs.readFileSync(\"later\");\n    static { fs.readFileSync(\"other\"); }\n    method(value = fs.readFileSync(\"default\")) { return value; }\n    [fs.readFileSync(\"key\")]() {}\n}\n";
        let found = findings("settings.ts", source, Language::TypeScript);
        assert_eq!(found.iter().map(|finding| finding.line).collect::<Vec<_>>(), [3, 5, 7]);
    }

    #[test]
    fn exempts_entrypoints_tests_and_destructured_public_env() {
        for path in [
            "__main__.py",
            "conftest.py",
            "migrations/env.py",
            "tests/test_payments.py",
        ] {
            assert!(findings(path, "API_KEY = os.environ['PAYMENTS_API_KEY']\n", Language::Python).is_empty());
        }
        assert!(
            findings(
                "vite.config.ts",
                "export const apiUrl = process.env.API_URL;\n",
                Language::TypeScript
            )
            .is_empty()
        );
        let source = "const { NODE_ENV } = process.env;\nconst { NODE_ENV: env = 'dev', NEXT_PUBLIC_API } = process.env;\nconst { NODE_ENV: mode, SECRET_KEY } = process.env;\n";
        let found = findings("src/env.ts", source, Language::TypeScript);
        assert_eq!(found.iter().map(|finding| finding.line).collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn reports_asyncio_primitives_but_not_threading_locks() {
        let source = "import asyncio\nimport threading\nfrom asyncio import Condition\nfrom threading import Lock\nLOCK = asyncio.Lock()\nSEM = asyncio.Semaphore(4)\nBSEM = asyncio.BoundedSemaphore(4)\nEVT = asyncio.Event()\nQUEUE = asyncio.Queue()\nCOND = Condition()\nTHREAD_LOCK = threading.Lock()\nPLAIN_LOCK = Lock()\n";
        let found = findings("state.py", source, Language::Python);
        assert_eq!(
            found.iter().map(|finding| finding.line).collect::<Vec<_>>(),
            [5, 6, 7, 8, 9, 10]
        );
    }
}
