use std::path::Path;
use std::sync::{Arc, LazyLock};

use rayon::prelude::*;
use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::super::common::{absolute_path, field_children, named_children, read_text_at};
use super::CHECK_ID;
use crate::files::classification::is_generated;
use crate::files::path_roles::{PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material};
use crate::imports::paths::{dirname, join};
use crate::imports::python_statements::parse_python_ast;
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{CheckedOutcome, Outcome};
use crate::syntax::node_text;

const EXEMPT_DIRS: &[&str] = &[
    "scripts",
    "migrations",
    "alembic",
    "docs",
    "examples",
    "benchmarks",
    "tools",
];
const EXEMPT_FILES: &[&str] = &[
    PYTEST_CONFTEST,
    "tasks.py",
    "noxfile.py",
    "fabfile.py",
    "setup.py",
    "manage.py",
];
const DEV_GROUP_NAMES: &[&str] = &["dev", "test", "tests", "lint", "docs", "typing", "check", "qa"];
const STDLIB_NAMES: &str = "__future__ _abc _aix_support _android_support _apple_support _ast _ast_unparse _asyncio _bisect _blake2 _bz2 _codecs _codecs_cn _codecs_hk _codecs_iso2022 _codecs_jp _codecs_kr _codecs_tw _collections _collections_abc _colorize _compat_pickle _contextvars _csv _ctypes _curses _curses_panel _datetime _dbm _decimal _elementtree _frozen_importlib _frozen_importlib_external _functools _gdbm _hashlib _heapq _hmac _imp _interpchannels _interpqueues _interpreters _io _ios_support _json _locale _lsprof _lzma _markupbase _math_integer _md5 _multibytecodec _multiprocessing _opcode _opcode_metadata _operator _osx_support _overlapped _pickle _posixshmem _posixsubprocess _py_abc _py_warnings _pydatetime _pydecimal _pyio _pylong _pyrepl _queue _random _remote_debugging _scproxy _sha1 _sha2 _sha3 _signal _sitebuiltins _socket _sqlite3 _sre _ssl _stat _statistics _string _strptime _struct _suggestions _symtable _sysconfig _thread _threading_local _tkinter _tokenize _tracemalloc _types _typing _uuid _warnings _weakref _weakrefset _winapi _wmi _zoneinfo _zstd abc annotationlib antigravity argparse array ast asyncio atexit base64 bdb binascii bisect builtins bz2 cProfile calendar cmath cmd code codecs codeop collections colorsys compileall compression concurrent configparser contextlib contextvars copy copyreg csv ctypes curses dataclasses datetime dbm decimal difflib dis doctest email encodings ensurepip enum errno faulthandler fcntl filecmp fileinput fnmatch fractions ftplib functools gc genericpath getopt getpass gettext glob graphlib grp gzip hashlib heapq hmac html http idlelib imaplib importlib inspect io ipaddress itertools json keyword linecache locale logging lzma mailbox marshal math mimetypes mmap modulefinder msvcrt multiprocessing netrc nt ntpath nturl2path numbers opcode operator optparse os pathlib pdb pickle pickletools pkgutil platform plistlib poplib posix posixpath pprint profile profiling pstats pty pwd py_compile pyclbr pydoc pydoc_data pyexpat queue quopri random re readline reprlib resource rlcompleter runpy sched secrets select selectors shelve shlex shutil signal site smtplib socket socketserver sqlite3 ssl stat statistics string stringprep struct subprocess symtable sys sysconfig syslog tabnanny tarfile tempfile termios textwrap this threading time timeit tkinter token tokenize tomllib trace traceback tracemalloc tty turtle turtledemo types typing typing_extensions unicodedata unittest urllib uuid venv warnings wave weakref webbrowser winreg winsound wsgiref xml xmlrpc zipapp zipfile zipimport zlib zoneinfo";

static STDLIB: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| STDLIB_NAMES.split(' ').collect());
static REQ_NAME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*([A-Za-z0-9][A-Za-z0-9._-]*)").expect("valid requirement name regex"));

#[derive(Debug, Clone, Default)]
struct PyDeps {
    runtime: FxHashSet<String>,
    dev: FxHashSet<String>,
    local: FxHashSet<String>,
}

#[derive(Default)]
struct PyprojectCache {
    by_dir: FxHashMap<String, Option<PyDeps>>,
    module_names: FxHashMap<String, FxHashSet<String>>,
    nearby: FxHashMap<String, FxHashSet<String>>,
}

fn norm_pkg(name: &str) -> String {
    let mut output = String::new();
    let mut in_separator = false;
    for ch in name.trim().to_lowercase().chars() {
        if matches!(ch, '-' | '_' | '.') {
            if !in_separator {
                output.push('_');
                in_separator = true;
            }
        } else {
            output.push(ch);
            in_separator = false;
        }
    }
    output
}

fn import_aliases(module: &str) -> Option<&'static [&'static str]> {
    match module {
        "pil" => Some(&["pillow"]),
        "yaml" => Some(&["pyyaml"]),
        "cv2" => Some(&["opencv_python", "opencv_python_headless", "opencv_contrib_python"]),
        "bs4" => Some(&["beautifulsoup4"]),
        "sklearn" => Some(&["scikit_learn"]),
        "dotenv" => Some(&["python_dotenv"]),
        "jwt" => Some(&["pyjwt"]),
        "jose" => Some(&["python_jose"]),
        "dateutil" => Some(&["python_dateutil"]),
        "crypto" => Some(&["pycryptodome", "pycryptodomex"]),
        "git" => Some(&["gitpython"]),
        "magic" => Some(&["python_magic"]),
        "multipart" => Some(&["python_multipart"]),
        "psycopg2" => Some(&["psycopg2", "psycopg2_binary"]),
        "serial" => Some(&["pyserial"]),
        "attr" => Some(&["attrs"]),
        "openssl" => Some(&["pyopenssl"]),
        "grpc" => Some(&["grpcio"]),
        "pydantic_settings" => Some(&["pydantic_settings"]),
        "tree_sitter" => Some(&["tree_sitter"]),
        "pkg_resources" => Some(&["setuptools"]),
        "skimage" => Some(&["scikit_image"]),
        "fitz" => Some(&["pymupdf"]),
        "docx" => Some(&["python_docx"]),
        "pptx" => Some(&["python_pptx"]),
        _ => None,
    }
}

fn transitives(dependency: &str) -> Option<&'static [&'static str]> {
    match dependency {
        "fastapi" => Some(&["starlette", "pydantic", "anyio", "uvicorn"]),
        "pydantic" => Some(&["pydantic_core", "annotated_types"]),
        "httpx" => Some(&["anyio", "httpcore", "h11", "certifi", "idna", "sniffio"]),
        "requests" => Some(&["urllib3", "certifi", "charset_normalizer", "idna"]),
        "boto3" => Some(&["botocore", "s3transfer", "jmespath"]),
        "flask" => Some(&["werkzeug", "jinja2", "markupsafe", "itsdangerous", "click", "blinker"]),
        "typer" => Some(&["click"]),
        "sqlalchemy" => Some(&["greenlet"]),
        "pytest" => Some(&["pluggy", "_pytest", "iniconfig", "packaging"]),
        "langchain" => Some(&["langchain_core"]),
        "aiohttp" => Some(&["multidict", "yarl", "attrs", "frozenlist", "aiosignal"]),
        "mistralai" => Some(&["pydantic", "httpx"]),
        "mistralai_agents" => Some(&["pydantic", "httpx"]),
        "mistralai_workflows" => Some(&["pydantic", "httpx", "temporalio"]),
        "pyjwt" => Some(&["cryptography"]),
        _ => None,
    }
}

fn matches_declared(module: &str, declared: &FxHashSet<String>) -> bool {
    if declared.contains(module) {
        return true;
    }
    if import_aliases(module).is_some_and(|aliases| aliases.iter().any(|alias| declared.contains(*alias))) {
        return true;
    }
    let prefix = format!("{module}_");
    declared.iter().any(|dependency| dependency.starts_with(&prefix))
}

fn parse_req_names(value: Option<&toml::Value>) -> FxHashSet<String> {
    value
        .and_then(toml::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(toml::Value::as_str)
                .filter_map(|raw| {
                    REQ_NAME_RE
                        .captures(raw)
                        .and_then(|captures| captures.get(1))
                        .map(|name| norm_pkg(name.as_str()))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn dir_module_names(base: &str) -> FxHashSet<String> {
    let mut names = FxHashSet::default();
    let Ok(entries) = std::fs::read_dir(base) else {
        return names;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if let Some(stem) = name.strip_suffix(".py") {
            names.insert(norm_pkg(stem));
        } else if entry.path().is_dir() {
            names.insert(norm_pkg(&name));
        }
    }
    names
}

fn local_modules(root: &str) -> FxHashSet<String> {
    let mut names = dir_module_names(root);
    names.extend(dir_module_names(&join(root, "src")));
    names
}

fn add_poetry_deps(data: &toml::Table, runtime: &mut FxHashSet<String>, dev: &mut FxHashSet<String>) {
    let Some(poetry) = data
        .get("tool")
        .and_then(toml::Value::as_table)
        .and_then(|tool| tool.get("poetry"))
        .and_then(toml::Value::as_table)
    else {
        return;
    };
    if let Some(dependencies) = poetry.get("dependencies").and_then(toml::Value::as_table) {
        runtime.extend(
            dependencies
                .keys()
                .filter(|name| name.to_lowercase() != "python")
                .map(|name| norm_pkg(name)),
        );
    }
    if let Some(dependencies) = poetry.get("dev-dependencies").and_then(toml::Value::as_table) {
        dev.extend(dependencies.keys().map(|name| norm_pkg(name)));
    }
}

fn load_pyproject_deps(path: &str) -> Option<PyDeps> {
    let text = std::fs::read_to_string(path).ok()?;
    let document = text.parse::<toml::Value>().ok()?;
    let data = document.as_table()?;
    let project = data.get("project").and_then(toml::Value::as_table);
    let mut runtime = project
        .map(|project| parse_req_names(project.get("dependencies")))
        .unwrap_or_default();
    let mut dev = FxHashSet::default();
    if let Some(name) = project
        .and_then(|project| project.get("name"))
        .and_then(toml::Value::as_str)
        .filter(|name| !name.is_empty())
    {
        runtime.insert(norm_pkg(name));
    }
    if let Some(groups) = project
        .and_then(|project| project.get("optional-dependencies"))
        .and_then(toml::Value::as_table)
    {
        for (group, requirements) in groups {
            let target = if DEV_GROUP_NAMES.contains(&group.to_lowercase().as_str()) {
                &mut dev
            } else {
                &mut runtime
            };
            target.extend(parse_req_names(Some(requirements)));
        }
    }
    if let Some(groups) = data.get("dependency-groups").and_then(toml::Value::as_table) {
        for (group, requirements) in groups {
            let target = if DEV_GROUP_NAMES.contains(&group.to_lowercase().as_str()) {
                &mut dev
            } else {
                &mut runtime
            };
            target.extend(parse_req_names(Some(requirements)));
        }
    }
    add_poetry_deps(data, &mut runtime, &mut dev);
    if runtime.is_empty() && dev.is_empty() {
        return None;
    }
    let direct: Vec<String> = runtime.iter().cloned().collect();
    for dependency in direct {
        if let Some(transitive) = transitives(&dependency) {
            runtime.extend(transitive.iter().map(|name| (*name).to_string()));
        }
    }
    let root = dirname(path).to_string();
    dev = dev.difference(&runtime).cloned().collect();
    Some(PyDeps {
        runtime,
        dev,
        local: local_modules(&root),
    })
}

impl PyprojectCache {
    fn names_in(&mut self, absolute_dir: &str) -> FxHashSet<String> {
        if let Some(cached) = self.module_names.get(absolute_dir) {
            return cached.clone();
        }
        let names = dir_module_names(absolute_dir);
        self.module_names.insert(absolute_dir.to_string(), names.clone());
        names
    }

    fn nearby_locals(&mut self, absolute_dir: &str) -> FxHashSet<String> {
        if let Some(cached) = self.nearby.get(absolute_dir) {
            return cached.clone();
        }
        let parent = dirname(absolute_dir).to_string();
        let mut names = self.names_in(absolute_dir);
        if parent != absolute_dir {
            names.extend(self.names_in(&parent));
        }
        self.nearby.insert(absolute_dir.to_string(), names.clone());
        names
    }

    fn find(&mut self, directory: &str) -> Option<PyDeps> {
        let mut trail = Vec::new();
        let mut current = directory.to_string();
        let mut result = None;
        loop {
            if let Some(cached) = self.by_dir.get(&current) {
                result = cached.clone();
                break;
            }
            trail.push(current.clone());
            let manifest = join(&current, "pyproject.toml");
            if Path::new(&manifest).is_file()
                && let Some(loaded) = load_pyproject_deps(&manifest)
            {
                result = Some(loaded);
                break;
            }
            let parent = dirname(&current).to_string();
            if parent == current || Path::new(&join(&current, ".git")).exists() {
                break;
            }
            current = parent;
        }
        for node in trail {
            self.by_dir.insert(node, result.clone());
        }
        result
    }
}

fn eligible_py_paths(paths: &[String]) -> Vec<(String, String)> {
    let unique: FxHashSet<String> = paths.iter().cloned().collect();
    let mut sorted: Vec<String> = unique.into_iter().collect();
    sorted.sort_unstable();
    sorted
        .into_iter()
        .filter_map(|path| {
            if !path.ends_with(".py") {
                return None;
            }
            let (directory, name) = path
                .rfind('/')
                .map_or(("", path.as_str()), |index| (&path[..index], &path[index + 1..]));
            let directory = directory.to_string();
            if EXEMPT_FILES.contains(&name)
                || TEST_FILE_NAME.is_match(name)
                || directory.split('/').any(|part| {
                    !part.is_empty()
                        && (EXEMPT_DIRS.contains(&part.to_lowercase().as_str()) || holds_test_material(part))
                })
            {
                return None;
            }
            Some((path, directory))
        })
        .collect()
}

fn type_checking_condition(text: &str, mut node: Node<'_>) -> bool {
    while node.kind() == "parenthesized_expression" && node.named_child_count() == 1 {
        let Some(inner) = node.named_child(0) else {
            break;
        };
        node = inner;
    }
    if node.kind() == "identifier" {
        return node_text(text, node) == "TYPE_CHECKING";
    }
    node.kind() == "attribute"
        && node
            .child_by_field_name("attribute")
            .is_some_and(|attribute| node_text(text, attribute) == "TYPE_CHECKING")
}

fn handler_catches_import_error(text: &str, handler: Node<'_>) -> bool {
    let raw = node_text(text, handler);
    let header = raw.split(':').next().unwrap_or(raw);
    let Some(mut exception) = header.strip_prefix("except") else {
        return false;
    };
    exception = exception.trim();
    if exception.is_empty() {
        return true;
    }
    let normalized = exception.split_whitespace().collect::<Vec<_>>().join(" ");
    exception = normalized.as_str();
    if let Some((kind, _)) = exception.split_once(" as ") {
        exception = kind.trim();
    }
    if exception.starts_with('(') && exception.ends_with(')') {
        return exception[1..exception.len() - 1]
            .split(',')
            .any(|name| matches!(name.trim(), "ImportError" | "ModuleNotFoundError"));
    }
    matches!(exception, "ImportError" | "ModuleNotFoundError")
}

fn skipped_branch(text: &str, node: Node<'_>) -> bool {
    node.kind() == "try_statement"
        && named_children(node)
            .into_iter()
            .any(|child| child.kind() == "except_clause" && handler_catches_import_error(text, child))
}

fn block_statements(node: Option<Node<'_>>) -> Vec<Node<'_>> {
    node.map(named_children).unwrap_or_default()
}

fn push_ordered<'a>(pending: &mut Vec<Node<'a>>, ordered: Vec<Node<'a>>) {
    pending.extend(ordered.into_iter().rev());
}

fn if_branch_statements<'a>(text: &str, node: Node<'a>) -> Option<Vec<Node<'a>>> {
    if node
        .child_by_field_name("condition")
        .is_some_and(|condition| type_checking_condition(text, condition))
    {
        return None;
    }
    let mut ordered = block_statements(node.child_by_field_name("consequence"));
    let mut skip_remaining = false;
    for alternative in named_children(node) {
        match alternative.kind() {
            "elif_clause" => {
                if skip_remaining
                    || alternative
                        .child_by_field_name("condition")
                        .is_some_and(|condition| type_checking_condition(text, condition))
                {
                    skip_remaining = true;
                    continue;
                }
                ordered.extend(block_statements(alternative.child_by_field_name("consequence")));
            }
            "else_clause" if !skip_remaining => {
                ordered.extend(block_statements(alternative.child_by_field_name("body")));
            }
            _ => {}
        }
    }
    Some(ordered)
}

fn try_branch_statements(node: Node<'_>) -> Vec<Node<'_>> {
    let children = named_children(node);
    let mut ordered = block_statements(node.child_by_field_name("body"));
    for kind in ["else_clause", "finally_clause", "except_clause"] {
        for child in children.iter().filter(|child| child.kind() == kind) {
            let body = if kind == "else_clause" {
                child.child_by_field_name("body")
            } else {
                named_children(*child).into_iter().find(|inner| inner.kind() == "block")
            };
            ordered.extend(block_statements(body));
        }
    }
    ordered
}

fn imported_root(text: &str, name: Node<'_>) -> String {
    let imported = if name.kind() == "aliased_import" {
        name.child_by_field_name("name").unwrap_or(name)
    } else {
        name
    };
    node_text(text, imported).split('.').next().unwrap_or("").to_string()
}

fn statement_imports(text: &str, node: Node<'_>, output: &mut Vec<(String, usize)>) {
    let line = node.start_position().row + 1;
    if node.kind() == "import_statement" {
        output.extend(
            field_children(node, "name")
                .into_iter()
                .map(|name| (imported_root(text, name), line)),
        );
        return;
    }
    let Some(module) = node.child_by_field_name("module_name") else {
        return;
    };
    let raw = node_text(text, module);
    if !raw.starts_with('.') && !raw.is_empty() {
        output.push((raw.split('.').next().unwrap_or("").to_string(), line));
    }
}

fn runtime_py_imports(text: &str) -> Vec<(String, usize)> {
    let Some(tree) = parse_python_ast(text) else {
        return Vec::new();
    };
    let mut output = Vec::new();
    let mut pending = named_children(tree.root_node());
    pending.reverse();
    while let Some(node) = pending.pop() {
        if skipped_branch(text, node) {
            continue;
        }
        if matches!(
            node.kind(),
            "import_statement" | "import_from_statement" | "future_import_statement"
        ) {
            statement_imports(text, node, &mut output);
            continue;
        }
        if node.kind() == "if_statement" {
            let Some(ordered) = if_branch_statements(text, node) else {
                continue;
            };
            push_ordered(&mut pending, ordered);
            continue;
        }
        if node.kind() == "try_statement" {
            push_ordered(&mut pending, try_branch_statements(node));
            continue;
        }
        let mut children = named_children(node);
        children.reverse();
        pending.extend(children);
    }
    output
}

fn file_findings(path: &str, text: &str, context: &PyContext) -> Vec<Finding> {
    let mut all_local = context.deps.local.clone();
    all_local.extend(context.nearby.iter().cloned());
    let mut seen = FxHashSet::default();
    let mut findings = Vec::new();
    for (raw_module, line) in runtime_py_imports(text) {
        if STDLIB.contains(raw_module.as_str()) || !seen.insert(raw_module.clone()) {
            continue;
        }
        let normalized = norm_pkg(&raw_module);
        if all_local.contains(&normalized) || matches_declared(&normalized, &context.deps.runtime) {
            continue;
        }
        if matches_declared(&normalized, &context.deps.dev) {
            findings.push(Finding::code(
                path,
                line,
                CHECK_ID,
                Severity::Error,
                format!("production code imports dev dependency '{raw_module}'; move it to [project.dependencies] or remove it"),
            ));
        } else if !context.deps.runtime.is_empty() {
            findings.push(Finding::code(
                path,
                line,
                CHECK_ID,
                Severity::Warning,
                format!("imports undeclared Python package '{raw_module}' not listed in pyproject.toml"),
            ));
        }
    }
    findings
}

struct PyContext {
    deps: Arc<PyDeps>,
    nearby: FxHashSet<String>,
}

fn deps_for(
    absolute_dir: &str,
    cache: &mut PyprojectCache,
    deps: &mut FxHashMap<String, Option<Arc<PyDeps>>>,
) -> Option<Arc<PyDeps>> {
    if let Some(cached) = deps.get(absolute_dir) {
        return cached.clone();
    }
    let loaded = cache.find(absolute_dir).map(Arc::new);
    deps.insert(absolute_dir.to_string(), loaded.clone());
    loaded
}

fn module_root(module: &str) -> &str {
    module.split('.').next().unwrap_or("")
}

/// Whether a cached module root is not a standard-library name. Roots folded
/// from non-ASCII identifiers are left to the exact walker, which reads the raw
/// source text.
fn root_may_report(root: &str) -> bool {
    !root.is_empty() && (!root.is_ascii() || !STDLIB.contains(root))
}

/// Whether a module root is not yet resolved by the manifest of its directory.
/// Roots folded from non-ASCII identifiers are left to the exact walker, which
/// reads the raw source text.
fn root_needs_review(root: &str, deps: &PyDeps) -> bool {
    if root.is_empty() {
        return false;
    }
    if !root.is_ascii() {
        return true;
    }
    if STDLIB.contains(root) {
        return false;
    }
    let normalized = norm_pkg(root);
    !deps.local.contains(&normalized) && !matches_declared(&normalized, &deps.runtime)
}

fn root_is_reportable(root: &str, context: &PyContext) -> bool {
    if !root_needs_review(root, &context.deps) {
        return false;
    }
    if !root.is_ascii() {
        return true;
    }
    let normalized = norm_pkg(root);
    if context.nearby.contains(&normalized) {
        return false;
    }
    matches_declared(&normalized, &context.deps.dev) || !context.deps.runtime.is_empty()
}

fn any_root(checked: &CheckedOutcome, predicate: impl Fn(&str) -> bool) -> bool {
    checked
        .py_imports
        .iter()
        .any(|(_, level, module, _)| *level == 0 && predicate(module_root(module)))
}

/// Whether the cached records contain an import that `runtime_py_imports` could
/// report. The cached records also cover guarded and dynamic imports, so this is
/// a superset: a false answer proves the exact walker would find nothing.
fn has_reportable_candidate(checked: &CheckedOutcome, context: &PyContext) -> bool {
    any_root(checked, |root| root_is_reportable(root, context))
}

fn exact_findings(path: &str, context: &PyContext, current: &str) -> Vec<Finding> {
    let Some(text) = read_text_at(current, path) else {
        return Vec::new();
    };
    if is_generated(&text) {
        return Vec::new();
    }
    file_findings(path, &text, context)
}

pub(super) fn check_at(paths: &[String], current: &str, outcomes: Option<&FxHashMap<String, Outcome>>) -> Vec<Finding> {
    let mut cache = PyprojectCache::default();
    let mut deps: FxHashMap<String, Option<Arc<PyDeps>>> = FxHashMap::default();
    let mut contexts: FxHashMap<String, Arc<PyContext>> = FxHashMap::default();
    let mut work: Vec<(String, Arc<PyContext>)> = Vec::new();
    for (path, relative_dir) in eligible_py_paths(paths) {
        let checked = match outcomes.and_then(|outcomes| outcomes.get(&path)) {
            Some(Outcome::Checked(checked)) => Some(checked),
            _ => None,
        };
        // Files that only import stdlib modules need neither a manifest nor a
        // re-parse, so they never touch the filesystem.
        if checked.is_some_and(|checked| !any_root(checked, root_may_report)) {
            continue;
        }
        let absolute_dir = absolute_path(current, &relative_dir);
        let Some(loaded) = deps_for(&absolute_dir, &mut cache, &mut deps) else {
            continue;
        };
        // Declared and local modules are settled by the manifest alone; only an
        // unresolved root makes the sibling-module scan worth paying for.
        if checked.is_some_and(|checked| !any_root(checked, |root| root_needs_review(root, &loaded))) {
            continue;
        }
        let context = if let Some(cached) = contexts.get(&absolute_dir) {
            cached.clone()
        } else {
            let nearby = cache.nearby_locals(&absolute_dir);
            let context = Arc::new(PyContext { deps: loaded, nearby });
            contexts.insert(absolute_dir.clone(), context.clone());
            context
        };
        if checked.is_some_and(|checked| !has_reportable_candidate(checked, &context)) {
            continue;
        }
        work.push((path, context));
    }
    work.par_iter()
        .flat_map_iter(|(path, context)| exact_findings(path, context, current).into_iter())
        .collect()
}
