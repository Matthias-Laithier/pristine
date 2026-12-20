use std::collections::HashMap;

use tree_sitter::Node;

use super::model::{Globals, Kind, Kinds};
use crate::syntax::parsing::top_level_statements;
use crate::syntax::python_calls::{import_bindings_in, qualified_callee};
use crate::syntax::{Language, ParsedFile, named_children, node_text};

const PYTHON_LITERALS: &[&str] = &[
    "list",
    "dictionary",
    "set",
    "list_comprehension",
    "dictionary_comprehension",
    "set_comprehension",
];
const PYTHON_BUILTIN_FACTORIES: &[&str] = &["dict", "list", "set"];
const COLLECTIONS_FACTORIES: &[&str] = &[
    "collections.defaultdict",
    "collections.Counter",
    "collections.OrderedDict",
    "collections.deque",
];
const COLLECTIONS_TOKENS: &[&str] = &["defaultdict", "Counter", "OrderedDict", "deque"];
const JS_REBINDABLE_KEYWORDS: &[&str] = &["let", "var"];
const JS_DECLARATION_KINDS: &[&str] = &["lexical_declaration", "variable_declaration"];

fn is_python_collection(value: Option<Node<'_>>, imports: Option<&HashMap<String, String>>, text: &str) -> bool {
    let Some(value) = value else {
        return false;
    };
    if value.kind() != "call" {
        return PYTHON_LITERALS.contains(&value.kind());
    }
    let callee = value
        .child_by_field_name("function")
        .map(|function| node_text(text, function))
        .unwrap_or("");
    if PYTHON_BUILTIN_FACTORIES.contains(&callee) {
        return true;
    }
    imports.is_some_and(|imports| {
        !imports.is_empty()
            && qualified_callee(callee, imports)
                .is_some_and(|qualified| COLLECTIONS_FACTORIES.contains(&qualified.as_str()))
    })
}

fn js_declared_kinds(declarator: Node<'_>, text: &str, rebindable: bool) -> Kinds {
    let mut value = declarator.child_by_field_name("value");
    if let Some(current) = value
        && current.kind() == "satisfies_expression"
    {
        value = named_children(current).into_iter().next();
    }
    let rebinds = Kinds::of(Kind::Rebinds);
    let Some(value) = value else {
        return if rebindable { rebinds } else { Kinds::EMPTY };
    };
    let mut kind = value.kind();
    if kind == "new_expression" {
        kind = value
            .child_by_field_name("constructor")
            .map(|constructor| node_text(text, constructor))
            .unwrap_or("");
    }
    let kind = match kind {
        "array" => Kind::Array,
        "object" => Kind::Object,
        "Map" | "Set" => Kind::Collection,
        _ if rebindable => return rebinds,
        _ => return Kinds::EMPTY,
    };
    let kinds = Kinds::of(kind);
    if rebindable { kinds.with(Kind::Rebinds) } else { kinds }
}

fn python_globals<'a>(parsed: &'a ParsedFile) -> Globals<'a> {
    let text = parsed.text.as_str();
    let pairs: Vec<(Node<'a>, Option<Node<'a>>)> = top_level_statements(parsed)
        .into_iter()
        .filter(|statement| statement.kind() == "assignment")
        .filter_map(|statement| {
            let left = statement.child_by_field_name("left")?;
            (left.kind() == "identifier").then(|| (left, statement.child_by_field_name("right")))
        })
        .collect();
    let calls = pairs
        .iter()
        .any(|(_, right)| right.is_some_and(|right| right.kind() == "call"));
    let collections = text.contains("collections") && COLLECTIONS_TOKENS.iter().any(|token| text.contains(token));
    let imports = (calls && collections).then(|| import_bindings_in(&parsed.text, parsed.root()));
    let mut globals = Globals::default();
    for (left, right) in pairs {
        if is_python_collection(right, imports.as_ref(), text) {
            globals.insert(node_text(text, left), Kinds::of(Kind::PythonCollection));
        }
    }
    globals
}

fn declare_script_globals<'a>(text: &'a str, statement: Node<'a>, rebindable: bool, globals: &mut Globals<'a>) {
    for declarator in named_children(statement) {
        let Some(name) = declarator
            .child_by_field_name("name")
            .filter(|name| name.kind() == "identifier")
        else {
            continue;
        };
        let kinds = js_declared_kinds(declarator, text, rebindable);
        if !kinds.is_empty() {
            globals.insert(node_text(text, name), kinds);
        }
    }
}

fn script_globals<'a>(parsed: &'a ParsedFile) -> Globals<'a> {
    let text = parsed.text.as_str();
    let mut globals = Globals::default();
    for statement in top_level_statements(parsed) {
        if !JS_DECLARATION_KINDS.contains(&statement.kind()) {
            continue;
        }
        let rebindable = statement
            .child(0)
            .is_some_and(|token| JS_REBINDABLE_KEYWORDS.contains(&node_text(text, token)));
        declare_script_globals(text, statement, rebindable, &mut globals);
    }
    globals
}

pub(super) fn module_globals<'a>(parsed: &'a ParsedFile) -> Globals<'a> {
    match parsed.language {
        Language::Python => python_globals(parsed),
        _ => script_globals(parsed),
    }
}

#[cfg(test)]
mod rust_tests {
    use super::super::rust::findings;
    use crate::syntax::{Language, ParsedFile};

    fn lines_at(path: &str, source: &str, is_test: bool) -> Vec<usize> {
        let parsed =
            ParsedFile::parse(path.to_string(), Language::Rust, source.to_string(), is_test).expect("valid Rust");
        findings(&parsed).iter().map(|finding| finding.line).collect()
    }

    fn lines(source: &str) -> Vec<usize> {
        lines_at("src/lib.rs", source, false)
    }

    #[test]
    fn reports_mutable_statics_and_production_writes() {
        assert_eq!(lines("static mut STATE: u32 = 0;\n"), [1]);
        let current = "static CURRENT_USER: LazyLock<Mutex<Option<User>>> = LazyLock::new(|| Mutex::new(None));\nfn set_user(user: User) {\n    CURRENT_USER.lock().unwrap().replace(user);\n}\n";
        assert_eq!(lines(current), [3]);
        let active = "static ACTIVE_CONFIG: Mutex<Config> = Mutex::new(Config);\nfn reload() {\n    ACTIVE_CONFIG.lock().unwrap();\n}\n";
        assert_eq!(lines(active), [3]);
    }

    #[test]
    fn exempts_infrastructure_and_read_only_singletons() {
        let source = concat!(
            "static REGEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(\"x\").unwrap());\n",
            "static ONCE: OnceLock<Mutex<State>> = OnceLock::new();\n",
            "static PARSED_CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(|| Mutex::new(Cache));\n",
            "fn production() {\n",
            "    REGEX.is_match(\"x\");\n",
            "    ONCE.set(Mutex::new(State));\n",
            "    PARSED_CACHE.lock().unwrap().insert(1);\n",
            "}\n"
        );
        assert!(lines(source).is_empty());
    }

    #[test]
    fn skips_test_files_and_test_scopes() {
        let source = concat!(
            "static CURRENT_USER: LazyLock<Mutex<Option<User>>> = LazyLock::new(|| Mutex::new(None));\n",
            "#[cfg(test)]\nstatic mut CONFIG_STATE: u32 = 0;\n",
            "#[cfg(test)]\nmod gated { static mut GATED_STATE: u32 = 0; }\n",
            "mod tests { static mut PLAIN_STATE: u32 = 0; }\n",
            "#[test]\nfn reset() {\n",
            "    CURRENT_USER.lock().unwrap();\n",
            "}\n"
        );
        assert!(lines(source).is_empty());
        assert!(lines_at("tests/lib.rs", "static mut STATE: u32 = 0;\n", true).is_empty());
    }
}
