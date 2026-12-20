use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;

use rustc_hash::FxHashMap;
use tree_sitter::Language as TsLanguage;

use crate::syntax::Language;

static GRAMMAR: OnceLock<Grammar> = OnceLock::new();

pub const DYNAMIC_IMPORT_FUNCTIONS: &[&str] = &["import_module", "__import__"];
pub const WILDCARD: &str = "*";

thread_local! {
    static IMPORT_CACHE: RefCell<SessionCache> = RefCell::new(SessionCache::default());
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PythonImport {
    pub line: usize,
    pub level: usize,
    pub module: String,
    pub names: Vec<String>,
}

impl PythonImport {
    pub fn bare(line: usize, level: usize, module: impl Into<String>) -> Self {
        Self::new(line, level, module, Vec::<String>::new())
    }

    pub fn new(
        line: usize,
        level: usize,
        module: impl Into<String>,
        names: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            line,
            level,
            module: module.into(),
            names: names.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Default)]
struct SessionCache {
    active: usize,
    entries: FxHashMap<String, Rc<Vec<PythonImport>>>,
}

pub fn enter_import_cache() {
    IMPORT_CACHE.with(|cache| cache.borrow_mut().active += 1);
}

pub fn exit_import_cache() {
    IMPORT_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.active = cache.active.saturating_sub(1);
        if cache.active == 0 {
            cache.entries.clear();
        }
    });
}

pub fn seed_import_cache(text: &str, imports: Vec<PythonImport>) {
    IMPORT_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.active > 0 {
            cache.entries.insert(text.to_string(), Rc::new(imports));
        }
    });
}

pub(super) fn cached_imports(text: &str) -> Option<Rc<Vec<PythonImport>>> {
    IMPORT_CACHE.with(|cache| {
        let cache = cache.borrow();
        if cache.active == 0 {
            None
        } else {
            cache.entries.get(text).cloned()
        }
    })
}

pub(super) fn store_imports(text: &str, imports: Vec<PythonImport>) -> Vec<PythonImport> {
    IMPORT_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.active > 0 {
            cache.entries.insert(text.to_string(), Rc::new(imports.clone()));
        }
        imports
    })
}

fn kind(language: &TsLanguage, name: &str) -> u16 {
    language.id_for_node_kind(name, true)
}

fn field(language: &TsLanguage, name: &str) -> u16 {
    language.field_id_for_name(name).map_or(0, |id| id.get())
}

macro_rules! define_grammar {
    ($($field:ident : $resolver:ident ($name:literal)),* $(,)?) => {
        #[derive(Default)]
        pub(super) struct Grammar {
            $(pub(super) $field: u16),*
        }

        fn build_grammar() -> Grammar {
            let language = Language::Python.ts_language();
            let mut grammar = Grammar::default();
            $(grammar.$field = $resolver(&language, $name);)*
            grammar
        }
    };
}

define_grammar! {
    import_statement: kind("import_statement"),
    import_from_statement: kind("import_from_statement"),
    future_import_statement: kind("future_import_statement"),
    aliased_import: kind("aliased_import"),
    dotted_name: kind("dotted_name"),
    call: kind("call"),
    attribute: kind("attribute"),
    identifier: kind("identifier"),
    keyword_argument: kind("keyword_argument"),
    string: kind("string"),
    interpolation: kind("interpolation"),
    block: kind("block"),
    decorated_definition: kind("decorated_definition"),
    function_definition: kind("function_definition"),
    class_definition: kind("class_definition"),
    with_statement: kind("with_statement"),
    except_clause: kind("except_clause"),
    case_clause: kind("case_clause"),
    if_statement: kind("if_statement"),
    elif_clause: kind("elif_clause"),
    for_statement: kind("for_statement"),
    while_statement: kind("while_statement"),
    else_clause: kind("else_clause"),
    try_statement: kind("try_statement"),
    finally_clause: kind("finally_clause"),
    match_statement: kind("match_statement"),
    body_field: field("body"),
    definition_field: field("definition"),
    consequence_field: field("consequence"),
    alternative_field: field("alternative"),
    module_name_field: field("module_name"),
    name_field: field("name"),
    attribute_field: field("attribute"),
    function_field: field("function"),
    arguments_field: field("arguments"),
}

pub(super) fn grammar() -> &'static Grammar {
    GRAMMAR.get_or_init(build_grammar)
}
