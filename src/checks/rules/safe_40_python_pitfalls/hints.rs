use crate::syntax::{Language, ParsedFile, kind_id_for};

pub(super) const VISITOR_KINDS: &[&str] = &[
    "call",
    "function_definition",
    "default_parameter",
    "typed_default_parameter",
    "class_definition",
    "list_comprehension",
    "dictionary_comprehension",
    "set_comprehension",
    "for_statement",
    "import_statement",
    "import_from_statement",
    "except_clause",
    "try_statement",
    "finally_clause",
];

const LEGACY_PACKAGES: &[&str] = &[
    "jose",
    "passlib",
    "pytz",
    "pkg_resources",
    "distutils",
    "async_asgi_testclient",
];

pub(super) struct KindIds {
    pub(super) call: u16,
    pub(super) function_def: u16,
    pub(super) default_param: u16,
    pub(super) typed_default_param: u16,
    pub(super) class_def: u16,
    pub(super) list_comp: u16,
    pub(super) dict_comp: u16,
    pub(super) set_comp: u16,
    pub(super) for_stmt: u16,
    pub(super) import_stmt: u16,
    pub(super) import_from_stmt: u16,
    pub(super) except_clause: u16,
    pub(super) try_stmt: u16,
    pub(super) finally_clause: u16,
}

impl KindIds {
    pub(super) fn python() -> Self {
        let lang = Language::Python;
        Self {
            call: kind_id_for(lang, "call"),
            function_def: kind_id_for(lang, "function_definition"),
            default_param: kind_id_for(lang, "default_parameter"),
            typed_default_param: kind_id_for(lang, "typed_default_parameter"),
            class_def: kind_id_for(lang, "class_definition"),
            list_comp: kind_id_for(lang, "list_comprehension"),
            dict_comp: kind_id_for(lang, "dictionary_comprehension"),
            set_comp: kind_id_for(lang, "set_comprehension"),
            for_stmt: kind_id_for(lang, "for_statement"),
            import_stmt: kind_id_for(lang, "import_statement"),
            import_from_stmt: kind_id_for(lang, "import_from_statement"),
            except_clause: kind_id_for(lang, "except_clause"),
            try_stmt: kind_id_for(lang, "try_statement"),
            finally_clause: kind_id_for(lang, "finally_clause"),
        }
    }
}

pub(super) struct TextHints {
    pub(super) bindings: bool,
    pub(super) calls: bool,
    pub(super) async_fn: bool,
    pub(super) defaults: bool,
    pub(super) classes: bool,
    pub(super) comprehensions: bool,
    pub(super) for_loops: bool,
    pub(super) imports: bool,
    pub(super) excepts: bool,
    pub(super) tries: bool,
    pub(super) finallies: bool,
}

fn has_asyncio_primitive(text: &str) -> bool {
    text.contains("asyncio")
        && ["Lock", "Semaphore", "Event", "Condition"]
            .iter()
            .any(|name| text.contains(name))
}

fn has_jump(text: &str) -> bool {
    text.contains("return") || text.contains("break") || text.contains("continue")
}

impl TextHints {
    pub(super) fn from_parsed(parsed: &ParsedFile) -> Self {
        let text = &parsed.text;
        let non_test = !parsed.is_test;
        let has_import = text.contains("import");
        let has_def = text.contains("def");
        let has_lambda = text.contains("lambda");
        let has_class = text.contains("class");
        let has_asyncio = text.contains("asyncio");
        let has_subprocess = text.contains("subprocess") || text.contains("Popen");
        let has_raise = non_test && text.contains("raise");
        let has_for = non_test && text.contains("for") && (has_lambda || has_def);
        let asyncio_run = has_asyncio && (text.contains("run") || text.contains("get_event_loop"));
        let alembic = non_test && text.contains("add_column") && text.contains("nullable");
        let legacy = has_import && LEGACY_PACKAGES.iter().any(|pkg| text.contains(pkg));
        let non_test_binding = non_test && (has_def || has_lambda || has_class || has_subprocess || has_asyncio);
        Self {
            bindings: has_import && (asyncio_run || non_test_binding),
            calls: asyncio_run || (non_test && (has_subprocess || has_asyncio_primitive(text))) || alembic,
            async_fn: non_test && text.contains("async"),
            defaults: non_test && (has_def || has_lambda),
            classes: non_test && has_class,
            comprehensions: has_for && has_lambda,
            for_loops: has_for,
            imports: legacy || (has_import && non_test && has_def),
            excepts: has_raise && text.contains("except"),
            tries: has_raise && text.contains("try"),
            finallies: non_test && has_jump(text) && text.contains("finally"),
        }
    }

    pub(super) fn any(&self) -> bool {
        self.calls
            || self.async_fn
            || self.defaults
            || self.classes
            || self.comprehensions
            || self.for_loops
            || self.imports
            || self.excepts
            || self.tries
            || self.finallies
    }
}
