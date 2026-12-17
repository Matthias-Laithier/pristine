use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use super::calls::{BoundedCall, UNKNOWN_ARGUMENT_KINDS};
use super::parsing::typed_subtree_nodes;
use super::{ParsedFile, children_by_field, node_text};
use crate::reports::findings::Severity;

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
    (
        "urllib.request.urlopen",
        BoundedCall {
            bound: "timeout",
            position: Some(2),
            severity: Severity::Error,
            fix: TIMEOUT_FIX,
        },
    ),
    (
        "socket.create_connection",
        BoundedCall {
            bound: "timeout",
            position: Some(1),
            severity: Severity::Error,
            fix: TIMEOUT_FIX,
        },
    ),
    (
        "smtplib.SMTP",
        BoundedCall {
            bound: "timeout",
            position: Some(3),
            severity: Severity::Error,
            fix: TIMEOUT_FIX,
        },
    ),
    (
        "smtplib.SMTP_SSL",
        BoundedCall {
            bound: "timeout",
            position: Some(3),
            severity: Severity::Error,
            fix: TIMEOUT_FIX,
        },
    ),
];

pub static DOTTED_CALLEE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A[A-Za-z_][\w.]*(\(\)\.\w+)?\z").expect("valid dotted callee regex"));

pub fn external_call(callee: &str) -> Option<BoundedCall> {
    EXTERNAL_CALLS
        .iter()
        .find_map(|(name, call)| (*name == callee).then_some(*call))
}

fn add_import_names(bindings: &mut HashMap<String, String>, text: &str, names: &[Node<'_>], prefix: &str) {
    for &name in names {
        if name.kind() == "aliased_import" {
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
            bindings.insert(local.to_string(), format!("{prefix}{resolved}"));
            continue;
        }
        let imported = node_text(text, name);
        if !prefix.is_empty() {
            bindings.insert(imported.to_string(), format!("{prefix}{imported}"));
            continue;
        }
        let local = imported.split('.').next().unwrap_or("");
        bindings.insert(local.to_string(), local.to_string());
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

pub fn positional_arguments<'a>(arguments: &[Node<'a>]) -> Vec<Node<'a>> {
    arguments
        .iter()
        .copied()
        .filter(|argument| argument.kind() != KEYWORD_ARGUMENT_KIND)
        .collect()
}

pub fn keyword_values<'a>(text: &str, arguments: &[Node<'a>]) -> HashMap<String, Node<'a>> {
    let mut result = HashMap::new();
    for &argument in arguments {
        if argument.kind() == KEYWORD_ARGUMENT_KIND {
            let name = argument
                .child_by_field_name("name")
                .map(|node| node_text(text, node))
                .unwrap_or("");
            let value = argument.child_by_field_name("value").unwrap_or(argument);
            result.insert(name.to_string(), value);
        }
    }
    result
}

pub fn keyword_arguments<'a>(text: &str, arguments: &[Node<'a>]) -> HashMap<String, Node<'a>> {
    keyword_values(text, arguments)
}

pub fn has_bound(text: &str, arguments: &[Node<'_>], call: &BoundedCall) -> bool {
    let mut positional = 0;
    let mut unknown = false;
    for &argument in arguments {
        let kind = argument.kind();
        if kind != KEYWORD_ARGUMENT_KIND {
            positional += 1;
            unknown |= UNKNOWN_ARGUMENT_KINDS.contains(&kind);
            continue;
        }
        let name = argument.child_by_field_name("name").map(|node| node_text(text, node));
        if name == Some(call.bound) {
            let value = argument.child_by_field_name("value").unwrap_or(argument);
            return node_text(text, value) != "None";
        }
    }
    call.position.is_some_and(|position| positional > position) || unknown
}

impl ParsedFile {
    pub fn import_bindings(&self) -> HashMap<String, String> {
        import_bindings(self)
    }

    pub fn imported_names(&self) -> HashSet<String> {
        imported_names(self)
    }
}
