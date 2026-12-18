use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};

static TOP_LEVEL_TYPE_IMPORT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:import|export)\s+type\s+").ok());
static NAMED_ONLY_IMPORT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:import|export)\s*\{\s*(?P<body>[^}]*)\}\s*from\b").ok());

pub const TEMPLATE_INTERPOLATION: &str = "${";
pub const MAX_NAMED_IMPORT_LINES: usize = 20;

const STRINGS: &[&str] = &[
    r"'[^'\\\n]*(?:\\.[^'\\\n]*)*'",
    r#""[^"\\\n]*(?:\\.[^"\\\n]*)*""#,
    r"`[^`\\]*(?:\\.[^`\\]*)*`",
];
const COMMENT: &str = r"/(?:/[^\n]*|\*.*?\*/)";

static TOKENS: LazyLock<Option<TokenPatterns>> = LazyLock::new(TokenPatterns::new);

fn specifier(name: &str) -> String {
    format!(
        "(?P<{name}>(?P<{name}_sq>'(?P<{name}_sv>[^'\"`\\n]+)')|\
         (?P<{name}_dq>\"(?P<{name}_dv>[^'\"`\\n]+)\")|\
         (?P<{name}_bq>`(?P<{name}_bv>[^'\"`\\n]+)`))"
    )
}

fn import_all() -> String {
    let ident = r"[A-Za-z_$][\w$]*";
    let star = format!(r"\*(?:\s+as\s+{ident})?");
    let named = format!(r"\{{\s*(?:{ident}(?:(?:\s*,\s*|\s+){ident})*\s*,?\s*)?\}}");
    let binding = format!(r"(?:{star}|{named}|{ident}(?:\s*,\s*(?:{star}|{named}))?)");
    format!(
        r"import(?:\s+(?:type\s+)?{binding}\s*\bfrom\s*{clause}|\s*{bare}|\s*\(\s*{call}\s*[,)])",
        binding = binding,
        clause = specifier("clause"),
        bare = specifier("bare"),
        call = specifier("call"),
    )
}

fn export_clause() -> String {
    let ident = r"[A-Za-z_$][\w$]*";
    let star = format!(r"\*(?:\s+as\s+{ident})?");
    let named = format!(r"\{{\s*(?:{ident}(?:(?:\s*,\s*|\s+){ident})*\s*,?\s*)?\}}");
    let binding = format!(r"(?:{star}|{named}|{ident}(?:\s*,\s*(?:{star}|{named}))?)");
    format!(
        r"export\s+(?:type\s+)?{binding}\s*\bfrom\s*{eclause}",
        binding = binding,
        eclause = specifier("eclause"),
    )
}

fn require_call() -> String {
    format!(r"require\s*\(\s*{rcall}\s*[,)]", rcall = specifier("rcall"))
}

fn url_call() -> String {
    format!(
        r"new\s+URL\s*\(\s*{url}\s*,\s*import\.meta\.url\s*\)",
        url = specifier("url")
    )
}

fn build_tokens(parts: &[&str]) -> Option<Regex> {
    RegexBuilder::new(&parts.join("|"))
        .dot_matches_new_line(true)
        .build()
        .ok()
}

pub(super) struct TokenPatterns {
    pub(super) import_only: Regex,
    pub(super) export_only: Regex,
    pub(super) import_require: Regex,
    pub(super) base: Regex,
    pub(super) require: Regex,
    pub(super) url: Regex,
    pub(super) all: Regex,
}

impl TokenPatterns {
    fn new() -> Option<Self> {
        let import = import_all();
        let export = export_clause();
        let require = require_call();
        let url = url_call();
        let build = |extra: &[&str]| -> Option<Regex> {
            let mut parts: Vec<&str> = STRINGS.to_vec();
            parts.push(COMMENT);
            parts.extend_from_slice(extra);
            build_tokens(&parts)
        };
        Some(Self {
            import_only: build(&[&import])?,
            export_only: build(&[&export])?,
            import_require: build(&[&import, &require])?,
            base: build(&[&import, &export])?,
            require: build(&[&import, &export, &require])?,
            url: build(&[&url, &import, &export])?,
            all: build(&[&url, &import, &export, &require])?,
        })
    }
}

pub(super) fn tokens() -> Option<&'static TokenPatterns> {
    TOKENS.as_ref()
}

fn type_named_specifier(text: &str) -> bool {
    let Some(rest) = text.strip_prefix("type") else {
        return false;
    };
    if !rest.starts_with(char::is_whitespace) {
        return false;
    }
    let words: Vec<&str> = rest.split_whitespace().collect();
    match words.as_slice() {
        [single] => *single != "as",
        [first, as_keyword, second] => *as_keyword == "as" && *first != "as" && !second.is_empty(),
        _ => false,
    }
}

pub(super) fn is_type_only_statement(statement: &str) -> bool {
    if let Some(found) = TOP_LEVEL_TYPE_IMPORT.as_ref().and_then(|regex| regex.find(statement)) {
        let rest = &statement[found.end()..];
        let from_boundary =
            rest == "from" || rest.starts_with("from ") || rest.starts_with("from\t") || rest.starts_with("from\n");
        let typed = rest
            .chars()
            .next()
            .is_some_and(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '$' | '*' | '{'));
        if !from_boundary && typed {
            return true;
        }
    }
    let Some(regex) = NAMED_ONLY_IMPORT.as_ref() else {
        return false;
    };
    let Some(named) = regex.captures(statement) else {
        return false;
    };
    let body = named.name("body").map(|body| body.as_str()).unwrap_or("");
    let items: Vec<&str> = body.split(',').map(str::trim).filter(|item| !item.is_empty()).collect();
    !items.is_empty() && items.iter().all(|item| type_named_specifier(item))
}
