use std::sync::LazyLock;

use rustc_hash::FxHashSet;

const STDLIB_NAMES: &str = concat!(
    "__future__ _abc _aix_support _android_support _apple_support _ast _ast_unparse _asyncio _bisect _blake2 _bz2 _codecs _codecs_cn _codecs_hk _codecs_iso2022 _codecs_jp _codecs_kr _codecs_tw _collections _collections_abc ",
    "_colorize _compat_pickle _contextvars _csv _ctypes _curses _curses_panel _datetime _dbm _decimal _elementtree _frozen_importlib _frozen_importlib_external _functools _gdbm _hashlib _heapq _hmac _imp _interpchannels ",
    "_interpqueues _interpreters _io _ios_support _json _locale _lsprof _lzma _markupbase _math_integer _md5 _multibytecodec _multiprocessing _opcode _opcode_metadata _operator _osx_support _overlapped _pickle _posixshmem ",
    "_posixsubprocess _py_abc _py_warnings _pydatetime _pydecimal _pyio _pylong _pyrepl _queue _random _remote_debugging _scproxy _sha1 _sha2 _sha3 _signal _sitebuiltins _socket _sqlite3 _sre _ssl _stat _statistics _string ",
    "_strptime _struct _suggestions _symtable _sysconfig _thread _threading_local _tkinter _tokenize _tracemalloc _types _typing _uuid _warnings _weakref _weakrefset _winapi _wmi _zoneinfo _zstd abc annotationlib antigravity ",
    "argparse array ast asyncio atexit base64 bdb binascii bisect builtins bz2 cProfile calendar cmath cmd code codecs codeop collections colorsys compileall compression concurrent configparser contextlib contextvars copy ",
    "copyreg csv ctypes curses dataclasses datetime dbm decimal difflib dis doctest email encodings ensurepip enum errno faulthandler fcntl filecmp fileinput fnmatch fractions ftplib functools gc genericpath getopt getpass ",
    "gettext glob graphlib grp gzip hashlib heapq hmac html http idlelib imaplib importlib inspect io ipaddress itertools json keyword linecache locale logging lzma mailbox marshal math mimetypes mmap modulefinder msvcrt ",
    "multiprocessing netrc nt ntpath nturl2path numbers opcode operator optparse os pathlib pdb pickle pickletools pkgutil platform plistlib poplib posix posixpath pprint profile profiling pstats pty pwd py_compile pyclbr ",
    "pydoc pydoc_data pyexpat queue quopri random re readline reprlib resource rlcompleter runpy sched secrets select selectors shelve shlex shutil signal site smtplib socket socketserver sqlite3 ssl stat statistics string ",
    "stringprep struct subprocess symtable sys sysconfig syslog tabnanny tarfile tempfile termios textwrap this threading time timeit tkinter token tokenize tomllib trace traceback tracemalloc tty turtle turtledemo types ",
    "typing typing_extensions unicodedata unittest urllib uuid venv warnings wave weakref webbrowser winreg winsound wsgiref xml xmlrpc zipapp zipfile zipimport zlib zoneinfo",
);

pub(super) static STDLIB: LazyLock<FxHashSet<&'static str>> = LazyLock::new(|| STDLIB_NAMES.split(' ').collect());
static REQUIREMENT_NAME: LazyLock<Option<regex::Regex>> =
    LazyLock::new(|| regex::Regex::new(r"^\s*([A-Za-z0-9][A-Za-z0-9._-]*)").ok());

pub(super) fn norm_pkg(name: &str) -> String {
    let trimmed = name.trim();
    let mut out = String::with_capacity(trimmed.len());
    let mut prev_sep = false;
    for ch in trimmed.chars() {
        if !matches!(ch, '-' | '_' | '.') {
            prev_sep = false;
            out.extend(ch.to_lowercase());
        } else if !prev_sep {
            out.push('_');
            prev_sep = true;
        }
    }
    out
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

pub(super) fn transitives(dependency: &str) -> Option<&'static [&'static str]> {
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

pub(super) fn matches_declared(module: &str, declared: &FxHashSet<String>) -> bool {
    declared.contains(module)
        || import_aliases(module).is_some_and(|aliases| aliases.iter().any(|alias| declared.contains(*alias)))
        || declared.iter().any(|dependency| {
            dependency
                .strip_prefix(module)
                .is_some_and(|rest| rest.starts_with('_'))
        })
}

pub(super) fn parse_req_names(value: Option<&toml::Value>) -> FxHashSet<String> {
    value
        .and_then(toml::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(toml::Value::as_str)
                .filter_map(requirement_name)
                .map(norm_pkg)
                .collect()
        })
        .unwrap_or_default()
}

fn requirement_name(requirement: &str) -> Option<&str> {
    let captures = REQUIREMENT_NAME.as_ref()?.captures(requirement)?;
    captures.get(1).map(|name| name.as_str())
}
