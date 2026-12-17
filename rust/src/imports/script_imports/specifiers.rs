//! JavaScript/TypeScript import specifier scanning.
//!
//! The token patterns intentionally mirror the Python regexes: strings and
//! comments are consumed as tokens so import-looking text inside them is
//! ignored, and every pattern is linear-time in Rust's regex engine.

use std::sync::LazyLock;

use regex::{Captures, Regex, RegexBuilder};

pub const TEMPLATE_INTERPOLATION: &str = "${";
pub const MAX_NAMED_IMPORT_LINES: usize = 20;

fn specifier(name: &str) -> String {
    format!(
        "(?P<{name}>(?P<{name}_sq>'(?P<{name}_sv>[^'\"`\\n]+)')|\
         (?P<{name}_dq>\"(?P<{name}_dv>[^'\"`\\n]+)\")|\
         (?P<{name}_bq>`(?P<{name}_bv>[^'\"`\\n]+)`))"
    )
}

const STRINGS: &[&str] = &[
    r"'[^'\\\n]*(?:\\.[^'\\\n]*)*'",
    r#""[^"\\\n]*(?:\\.[^"\\\n]*)*""#,
    r"`[^`\\]*(?:\\.[^`\\]*)*`",
];

const COMMENT: &str = r"/(?:/[^\n]*|\*.*?\*/)";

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

fn build_tokens(parts: &[&str]) -> Regex {
    RegexBuilder::new(&parts.join("|"))
        .dot_matches_new_line(true)
        .build()
        .expect("script specifier token regex is valid")
}

const SPECIFIER_GROUPS: &[&str] = &["clause", "eclause", "bare", "call", "rcall", "url"];

struct TokenPatterns {
    import_only: Regex,
    export_only: Regex,
    import_require: Regex,
    base: Regex,
    require: Regex,
    url: Regex,
    all: Regex,
}

impl TokenPatterns {
    fn new() -> Self {
        let import = import_all();
        let export = export_clause();
        let require = require_call();
        let url = url_call();
        let build = |extra: &[&str]| -> Regex {
            let mut parts: Vec<&str> = STRINGS.to_vec();
            parts.push(COMMENT);
            parts.extend_from_slice(extra);
            build_tokens(&parts)
        };
        Self {
            import_only: build(&[&import]),
            export_only: build(&[&export]),
            import_require: build(&[&import, &require]),
            base: build(&[&import, &export]),
            require: build(&[&import, &export, &require]),
            url: build(&[&url, &import, &export]),
            all: build(&[&url, &import, &export, &require]),
        }
    }
}

static TOKENS: LazyLock<TokenPatterns> = LazyLock::new(TokenPatterns::new);

static RELATIVE_SPECIFIER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\.\.?(/|$)").expect("relative specifier regex is valid"));
static NAMED_IMPORT: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(r#"^\s*(?:import|export)\s+(?:type\s+)?\{([^}]+)\}\s+from\s+['"`]"#)
        .dot_matches_new_line(true)
        .build()
        .expect("named import regex is valid")
});
static NAMED_SPEC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:type\s+)?([A-Za-z_$][\w$]*)").expect("named specifier regex is valid"));
static TOP_LEVEL_TYPE_IMPORT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:import|export)\s+type\s+").expect("top level type import regex is valid"));
static NAMED_ONLY_IMPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:import|export)\s*\{\s*(?P<body>[^}]*)\}\s*from\b").expect("named only import regex is valid")
});

pub fn is_relative_specifier(specifier: &str) -> bool {
    !specifier.is_empty()
        && specifier.starts_with('.')
        && (specifier.starts_with("./") || specifier.starts_with("../") || matches!(specifier, "." | ".."))
}

pub fn is_member_access(text: &str, position: usize) -> bool {
    if position == 0 {
        return false;
    }
    match text[..position].chars().next_back() {
        Some(previous) => previous.is_alphanumeric() || matches!(previous, '_' | '$' | '.'),
        None => false,
    }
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

fn is_type_only_statement(statement: &str) -> bool {
    if let Some(captures) = TOP_LEVEL_TYPE_IMPORT.captures(statement) {
        let rest = &statement[captures.get(0).map(|m| m.end()).unwrap_or(0)..];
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
    let Some(named) = NAMED_ONLY_IMPORT.captures(statement) else {
        return false;
    };
    let body = named.name("body").map(|body| body.as_str()).unwrap_or("");
    let items: Vec<&str> = body.split(',').map(str::trim).filter(|item| !item.is_empty()).collect();
    !items.is_empty() && items.iter().all(|item| type_named_specifier(item))
}

fn select_pattern_and_limit(text: &str) -> Option<(&'static Regex, usize)> {
    let last_import = text.rfind("import");
    let last_require = text.rfind("require");
    let last_from = text.rfind("from");
    let last_export = last_from
        .filter(|from| *from > 0)
        .and_then(|from| text[..from].rfind("export"));
    if last_import.is_none() && last_require.is_none() && last_export.is_none() {
        return None;
    }
    let mut limit = [last_import, last_require, last_export]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(0);
    if last_import.is_some() && text.contains("import.meta.url") {
        limit = limit.max(text.rfind("import.meta.url").unwrap_or(limit));
        let pattern = if last_require.is_some() {
            &TOKENS.all
        } else {
            &TOKENS.url
        };
        return Some((pattern, limit));
    }
    let pattern = if last_require.is_some() {
        if last_export.is_some() {
            &TOKENS.require
        } else {
            &TOKENS.import_require
        }
    } else if last_export.is_some() {
        if last_import.is_some() {
            &TOKENS.base
        } else {
            &TOKENS.export_only
        }
    } else {
        &TOKENS.import_only
    };
    Some((pattern, limit))
}

fn specifier_value<'a>(captures: &'a Captures<'a>, name: &str) -> Option<&'a str> {
    for suffix in ["_sv", "_dv", "_bv"] {
        let group = format!("{name}{suffix}");
        if let Some(value) = captures.name(&group) {
            return Some(value.as_str());
        }
    }
    None
}

fn matched_specifier<'a>(captures: &'a Captures<'a>) -> Option<&'a str> {
    for name in SPECIFIER_GROUPS {
        if let Some(value) = specifier_value(captures, name) {
            return Some(value);
        }
    }
    None
}

fn scan_specifiers(text: &str, runtime_only: bool) -> Vec<(String, usize)> {
    let Some((pattern, limit)) = select_pattern_and_limit(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut line = 1usize;
    let mut previous_start = 0usize;
    let bytes = text.as_bytes();
    for captures in pattern.captures_iter(text) {
        let whole = match captures.get(0) {
            Some(whole) => whole,
            None => continue,
        };
        let start = whole.start();
        if start > limit {
            break;
        }
        let Some(specifier) = matched_specifier(&captures) else {
            continue;
        };
        if specifier.contains(TEMPLATE_INTERPOLATION) {
            continue;
        }
        if is_member_access(text, start) {
            continue;
        }
        if runtime_only && is_type_only_statement(whole.as_str()) {
            continue;
        }
        line += memchr::memchr_iter(b'\n', &bytes[previous_start..start]).count();
        previous_start = start;
        out.push((specifier.to_string(), line));
    }
    out
}

pub fn raw_script_specifiers(text: &str) -> Vec<(String, usize)> {
    scan_specifiers(text, false)
}

pub fn relative_specifiers(text: &str) -> Vec<(String, usize)> {
    scan_specifiers(text, false)
        .into_iter()
        .filter(|(specifier, _)| is_relative_specifier(specifier))
        .collect()
}

pub fn script_external_imports(text: &str, runtime_only: bool) -> Vec<(String, usize)> {
    scan_specifiers(text, runtime_only)
        .into_iter()
        .filter(|(specifier, _)| !is_relative_specifier(specifier))
        .collect()
}

pub fn script_named_at(lines: &[String], line: usize) -> Option<Vec<String>> {
    let start = line.saturating_sub(1);
    let end = (start + MAX_NAMED_IMPORT_LINES).min(lines.len());
    if start >= end {
        return None;
    }
    let joined = lines[start..end].join("\n");
    let captures = NAMED_IMPORT.captures(&joined)?;
    let body = captures.get(1)?.as_str();
    let names: Vec<String> = body
        .split(',')
        .filter_map(|specifier| {
            NAMED_SPEC
                .captures(specifier.trim())
                .and_then(|captured| captured.get(1).map(|name| name.as_str().to_string()))
        })
        .collect();
    Some(names)
}

pub fn encode_script_named_imports(text: &str, specs: Option<&[(String, usize)]>) -> String {
    let owned;
    let found = match specs {
        Some(specs) => specs,
        None => {
            owned = raw_script_specifiers(text);
            &owned
        }
    };
    if found.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let mut seen = rustc_hash::FxHashSet::default();
    let mut rows = Vec::new();
    for (_, line) in found {
        if !seen.insert(*line) {
            continue;
        }
        if let Some(names) = script_named_at(&lines, *line) {
            rows.push(format!("{line}:{}", names.join(",")));
        }
    }
    if rows.is_empty() {
        String::new()
    } else {
        format!("\n{}\n", rows.join("\n"))
    }
}

/// Python `posixpath`-style relative check used by tests.
pub fn matches_relative_regex(specifier: &str) -> bool {
    RELATIVE_SPECIFIER.is_match(specifier)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn specs(text: &str) -> Vec<String> {
        raw_script_specifiers(text)
            .into_iter()
            .map(|(specifier, _)| specifier)
            .collect()
    }

    #[test]
    fn relative_specifier_detection() {
        assert!(is_relative_specifier("./a"));
        assert!(is_relative_specifier("../a"));
        assert!(is_relative_specifier("."));
        assert!(is_relative_specifier(".."));
        assert!(!is_relative_specifier(".a"));
        assert!(!is_relative_specifier("/a"));
        assert!(!is_relative_specifier(""));
        assert!(matches_relative_regex("./a"));
    }

    #[test]
    fn extracts_esm_imports_exports_and_requires() {
        let source = "import a from 'pkg-a';\nimport { b, c as d } from \"pkg-b\";\nexport * from 'pkg-c';\nconst x = require('pkg-d');\n";
        assert_eq!(specs(source), vec!["pkg-a", "pkg-b", "pkg-c", "pkg-d"]);
    }

    #[test]
    fn ignores_strings_comments_and_template_interpolation() {
        let source = "// import ignored from 'commented';\n/* import also from 'blocked'; */\nconst s = \"import not from 'string'\";\nimport real from 'real';\nconst t = `import ${x} from 'template'`;\n";
        assert_eq!(specs(source), vec!["real"]);
    }

    #[test]
    fn reports_one_based_line_numbers() {
        let source = "\n\nimport a from 'first';\n\nrequire('second');\n";
        assert_eq!(
            raw_script_specifiers(source),
            vec![("first".to_string(), 3), ("second".to_string(), 5)]
        );
    }

    #[test]
    fn ignores_member_access() {
        assert_eq!(specs("obj.import('x');\nimport a from 'y';\n"), vec!["y"]);
        assert!(is_member_access("obj.x", 4));
        assert!(!is_member_access(" x", 1));
    }

    #[test]
    fn runtime_only_skips_type_only_statements() {
        let source = "import type { Foo } from 'react';\nimport { type A, type B } from 'type-only-pkg';\nexport { type C } from 'type-only-reexport';\nimport { type A, B } from 'mixed-pkg';\nimport type from 'default-type-pkg';\nimport { type as myType } from 'aliased-type-pkg';\n";
        let runtime: Vec<String> = script_external_imports(source, true)
            .into_iter()
            .map(|(specifier, _)| specifier)
            .collect();
        assert_eq!(runtime, vec!["mixed-pkg", "default-type-pkg", "aliased-type-pkg"]);
        let all: Vec<String> = script_external_imports(source, false)
            .into_iter()
            .map(|(specifier, _)| specifier)
            .collect();
        assert!(all.contains(&"react".to_string()));
        assert!(all.contains(&"type-only-pkg".to_string()));
    }

    #[test]
    fn handles_export_only_files_without_backtracking() {
        let source = "export const a = 1\n".repeat(4000);
        let started = std::time::Instant::now();
        assert!(script_external_imports(&source, false).is_empty());
        assert!(started.elapsed().as_secs_f64() < 1.0);
    }

    #[test]
    fn supports_import_meta_url_and_require() {
        let source = "const worker = new URL('./worker.ts', import.meta.url);\nconst other = require('other');\n";
        let found = specs(source);
        assert!(found.contains(&"./worker.ts".to_string()));
        assert!(found.contains(&"other".to_string()));
    }

    #[test]
    fn named_imports_at_line() {
        let lines: Vec<String> = "import {\n  Alpha,\n  Beta as Gamma,\n  type Delta,\n} from './mod';"
            .lines()
            .map(str::to_string)
            .collect();
        assert_eq!(
            script_named_at(&lines, 1),
            Some(vec!["Alpha".to_string(), "Beta".to_string(), "Delta".to_string()])
        );
        assert_eq!(script_named_at(&lines, 2), None);
    }

    #[test]
    fn encodes_named_imports_per_line() {
        let source = "import { Alpha, Beta } from './a';\nimport './side';\nimport { Gamma } from './c';\n";
        let encoded = encode_script_named_imports(source, None);
        assert_eq!(encoded, "\n1:Alpha,Beta\n3:Gamma\n");
        assert_eq!(encode_script_named_imports("const x = 1;", None), "");
    }

    #[test]
    fn type_only_statement_detection_matches_python() {
        assert!(is_type_only_statement("import type { Foo } from 'x'"));
        assert!(is_type_only_statement("import { type A, type B } from 'x'"));
        assert!(!is_type_only_statement("import type from 'x'"));
        assert!(!is_type_only_statement("import { type as alias } from 'x'"));
        assert!(!is_type_only_statement("import { type A, B } from 'x'"));
    }
}
