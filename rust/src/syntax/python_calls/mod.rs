use std::collections::{HashMap, HashSet};

use tree_sitter::Node;

use super::calls::{BoundedCall, UNKNOWN_ARGUMENT_KINDS};
use super::parsing::typed_subtree_nodes;
use super::{ParsedFile, children_by_field, node_text};
use crate::reports::findings::Severity;

mod arguments;

pub use arguments::{has_bound, keyword_arguments, keyword_values, positional_arguments};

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

fn add_import_names(bindings: &mut HashMap<String, String>, text: &str, names: &[Node<'_>], prefix: &str) {
    for &name in names {
        let (local, resolved) = import_binding(text, name, prefix);
        bindings.insert(local, resolved);
    }
}

fn compute_import_bindings(text: &str, imports: Vec<Node<'_>>) -> HashMap<String, String> {
    let mut bindings = HashMap::new();
    for node in imports {
        let names = children_by_field(node, "name");
        if node.kind() == "import_statement" {
            add_import_names(&mut bindings, text, &names, "");
            continue;
        }
        if let Some(module) = node.child_by_field_name("module_name")
            && module.kind() == "dotted_name"
        {
            let prefix = format!("{}.", node_text(text, module));
            add_import_names(&mut bindings, text, &names, &prefix);
        }
    }
    bindings
}

pub fn import_bindings(source: &ParsedFile) -> HashMap<String, String> {
    compute_import_bindings(&source.text, source.nodes_of(IMPORT_KINDS))
}

pub fn import_bindings_in<'a>(text: &str, source: Node<'a>) -> HashMap<String, String> {
    compute_import_bindings(text, typed_subtree_nodes(source, IMPORT_KINDS))
}

pub fn import_binding(text: &str, name: Node<'_>, prefix: &str) -> (String, String) {
    let alias = name.child_by_field_name("alias").map(|node| node_text(text, node));
    let imported = name
        .child_by_field_name("name")
        .map(|node| node_text(text, node))
        .unwrap_or_else(|| node_text(text, name));
    let local = alias.unwrap_or_else(|| {
        if prefix.is_empty() {
            imported.split('.').next().unwrap_or("")
        } else {
            imported
        }
    });
    let resolved = if !prefix.is_empty() || alias.is_some() {
        imported
    } else {
        local
    };
    (local.to_string(), format!("{prefix}{resolved}"))
}

fn compute_imported_names(text: &str, imports: Vec<Node<'_>>) -> HashSet<String> {
    imports
        .into_iter()
        .flat_map(|node| children_by_field(node, "name"))
        .map(|name| local_name(text, name))
        .collect()
}

pub fn imported_names(source: &ParsedFile) -> HashSet<String> {
    compute_imported_names(&source.text, source.nodes_of(IMPORT_KINDS))
}

pub fn imported_names_in(text: &str, source: Node<'_>) -> HashSet<String> {
    compute_imported_names(text, typed_subtree_nodes(source, IMPORT_KINDS))
}

pub fn local_name(text: &str, name: Node<'_>) -> String {
    let bound = name
        .child_by_field_name("alias")
        .or_else(|| name.child_by_field_name("name"))
        .unwrap_or(name);
    node_text(text, bound).split('.').next().unwrap_or("").to_string()
}

pub fn qualified_callee(callee: &str, bindings: &HashMap<String, String>) -> Option<String> {
    let (head, rest) = callee.split_once('.').unwrap_or((callee, ""));
    let base = bindings.get(head)?;
    if !callee.contains('.') && is_ascii_identifier(head) {
        return Some(base.clone());
    }
    if !DOTTED_CALLEE.is_match(callee) {
        return None;
    }
    Some(format!("{base}.{rest}"))
}

fn is_ascii_identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte == b'_' || byte.is_ascii_alphabetic())
        && bytes.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
}

impl ParsedFile {
    pub fn import_bindings(&self) -> HashMap<String, String> {
        import_bindings(self)
    }

    pub fn imported_names(&self) -> HashSet<String> {
        imported_names(self)
    }
}
