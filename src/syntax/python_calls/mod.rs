use std::collections::{HashMap, HashSet};

use super::ParsedFile;
use super::calls::{BoundedCall, UNKNOWN_ARGUMENT_KINDS};
use crate::reports::findings::Severity;

mod arguments;
mod imports;

pub use arguments::{has_bound, keyword_arguments, keyword_values, positional_arguments};
pub use imports::{
    import_binding, import_bindings, import_bindings_in, import_bindings_ref, imported_names, imported_names_in,
    imported_names_ref, local_name,
};

pub const KEYWORD_ARGUMENT_KIND: &str = "keyword_argument";
pub const IMPORT_KINDS: &[&str] = &["import_statement", "import_from_statement"];
pub const TIMEOUT_FIX: &str = "pass timeout=<seconds> sized to the operation's latency budget";
pub const HTTP_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "head", "options", "request"];
pub const SUBPROCESS_FUNCTIONS: &[&str] = &["run", "call", "check_call", "check_output"];
pub const KEYWORD_TIMEOUT: BoundedCall = BoundedCall {
    bound: "timeout",
    position: None,
    severity: Severity::Error,
    fix: TIMEOUT_FIX,
};
pub const EXTERNAL_CALLS: &[(&str, BoundedCall)] = &[
    ("requests.get", KEYWORD_TIMEOUT),
    ("requests.post", KEYWORD_TIMEOUT),
    ("requests.put", KEYWORD_TIMEOUT),
    ("requests.patch", KEYWORD_TIMEOUT),
    ("requests.delete", KEYWORD_TIMEOUT),
    ("requests.head", KEYWORD_TIMEOUT),
    ("requests.options", KEYWORD_TIMEOUT),
    ("requests.request", KEYWORD_TIMEOUT),
    ("requests.Session().get", KEYWORD_TIMEOUT),
    ("requests.Session().post", KEYWORD_TIMEOUT),
    ("requests.Session().put", KEYWORD_TIMEOUT),
    ("requests.Session().patch", KEYWORD_TIMEOUT),
    ("requests.Session().delete", KEYWORD_TIMEOUT),
    ("requests.Session().head", KEYWORD_TIMEOUT),
    ("requests.Session().options", KEYWORD_TIMEOUT),
    ("requests.Session().request", KEYWORD_TIMEOUT),
    ("subprocess.run", KEYWORD_TIMEOUT),
    ("subprocess.call", KEYWORD_TIMEOUT),
    ("subprocess.check_call", KEYWORD_TIMEOUT),
    ("subprocess.check_output", KEYWORD_TIMEOUT),
    ("urllib.request.urlopen", positional_timeout(2)),
    ("socket.create_connection", positional_timeout(1)),
    ("smtplib.SMTP", positional_timeout(3)),
    ("smtplib.SMTP_SSL", positional_timeout(3)),
];

pub const DOTTED_CALLEE: DottedCallee = DottedCallee;
pub struct DottedCallee;
impl DottedCallee {
    pub fn is_match(&self, callee: &str) -> bool {
        let head = match callee.split_once("().") {
            Some((head, tail)) => {
                if tail.is_empty() || !tail.chars().all(is_word) {
                    return false;
                }
                head
            }
            None => callee,
        };
        let mut characters = head.chars();
        characters
            .next()
            .is_some_and(|first| first == '_' || first.is_ascii_alphabetic())
            && characters.all(|character| is_word(character) || character == '.')
    }
}

fn is_word(character: char) -> bool {
    character == '_' || character.is_alphanumeric()
}

const fn positional_timeout(position: usize) -> BoundedCall {
    BoundedCall {
        bound: "timeout",
        position: Some(position),
        severity: Severity::Error,
        fix: TIMEOUT_FIX,
    }
}

pub fn external_call(callee: &str) -> Option<BoundedCall> {
    EXTERNAL_CALLS
        .iter()
        .find_map(|(name, call)| (*name == callee).then_some(*call))
}

pub fn qualified_callee(callee: &str, bindings: &HashMap<String, String>) -> Option<String> {
    let (head, dot, rest) = match callee.split_once('.') {
        Some((head, rest)) => (head, ".", rest),
        None => (callee, "", ""),
    };
    let base = bindings.get(head)?;
    if dot.is_empty() && is_ascii_identifier(head) {
        return Some(base.clone());
    }
    DOTTED_CALLEE.is_match(callee).then(|| format!("{base}{dot}{rest}"))
}

fn is_ascii_identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte == b'_' || byte.is_ascii_alphabetic())
        && bytes.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
}

pub(super) fn collect_import_nodes<'a>(text: &str, root: tree_sitter::Node<'a>) -> Vec<tree_sitter::Node<'a>> {
    static IMPORT_FINDER: std::sync::LazyLock<memchr::memmem::Finder<'static>> =
        std::sync::LazyLock::new(|| memchr::memmem::Finder::new(b"import"));
    let bytes = text.as_bytes();
    let slice = bytes.get(root.start_byte()..root.end_byte()).unwrap_or(&[]);
    if IMPORT_FINDER.find(slice).is_none() {
        return Vec::new();
    }
    let import_id = crate::syntax::kind_id_for(crate::syntax::Language::Python, "import_statement");
    let from_id = crate::syntax::kind_id_for(crate::syntax::Language::Python, "import_from_statement");
    walk_import_nodes(bytes, &IMPORT_FINDER, root, import_id, from_id)
}

fn advance_cursor(cursor: &mut tree_sitter::TreeCursor<'_>) -> bool {
    if cursor.goto_next_sibling() {
        return true;
    }
    while cursor.goto_parent() {
        if cursor.goto_next_sibling() {
            return true;
        }
    }
    false
}

fn walk_import_nodes<'a>(
    bytes: &[u8],
    finder: &memchr::memmem::Finder<'_>,
    root: tree_sitter::Node<'a>,
    import_id: u16,
    from_id: u16,
) -> Vec<tree_sitter::Node<'a>> {
    let mut out = Vec::new();
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        let kind = node.kind_id();
        let is_import = kind == import_id || kind == from_id;
        if is_import {
            out.push(node);
        }
        let slice = bytes.get(node.start_byte()..node.end_byte()).unwrap_or(&[]);
        if !is_import && finder.find(slice).is_some() && cursor.goto_first_child() {
            continue;
        }
        if !advance_cursor(&mut cursor) {
            return out;
        }
    }
}

impl ParsedFile {
    pub fn import_bindings(&self) -> HashMap<String, String> {
        import_bindings(self)
    }

    pub fn import_bindings_ref(&self) -> &HashMap<String, String> {
        import_bindings_ref(self)
    }

    pub fn imported_names(&self) -> HashSet<String> {
        imported_names(self)
    }

    pub fn imported_names_ref(&self) -> &HashSet<String> {
        imported_names_ref(self)
    }
}
