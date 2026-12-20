use super::check_import_time_work;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

fn parse(path: &str, source: &str, is_test: bool) -> ParsedFile {
    ParsedFile::parse(path.to_string(), Language::Rust, source.to_string(), is_test).expect("parse Rust fixture")
}

fn work(source: &str) -> Vec<Finding> {
    check_import_time_work(&parse("src/lib.rs", source, false))
}

fn lines(findings: &[Finding]) -> Vec<usize> {
    findings.iter().map(|finding| finding.line).collect()
}

#[test]
fn flags_lazy_lock_network_and_process_work() {
    let source = r#"static HTTP: LazyLock<Response> = LazyLock::new(|| reqwest::blocking::get("https://example.com"));
static TCP: LazyLock<TcpStream> = LazyLock::new(|| TcpStream::connect("localhost:80"));
static UDP: LazyLock<UdpSocket> = LazyLock::new(|| UdpSocket::bind("localhost:0"));
static CLIENT: LazyLock<Response> = LazyLock::new(|| Client::new().get("https://example.com").send());
static OUTPUT: LazyLock<Output> = LazyLock::new(|| Command::new("tool").output());
static STATUS: LazyLock<ExitStatus> = LazyLock::new(|| Command::new("tool").status());
static CHILD: LazyLock<Child> = LazyLock::new(|| Command::new("tool").spawn());
"#;
    let found = work(source);
    assert_eq!(lines(&found), [1, 2, 3, 4, 5, 6, 7]);
    assert!(found.iter().all(|finding| finding.severity == Severity::Error));
    assert!(
        found[0]
            .message
            .starts_with("network call or client construction at import time ('")
    );
    assert!(
        found[4]
            .message
            .starts_with("thread or process start at import time ('")
    );
    assert!(
        found[0]
            .message
            .ends_with("'); move it into a function the entrypoint calls")
    );
}

#[test]
fn flags_ctor_database_connections_with_standard_message() {
    let source = r#"#[ctor::ctor]
fn initialize() {
    let pg = PgPool::connect("postgres");
    let sqlite = SqlitePool::connect("sqlite");
    let redis = redis::Client::open("redis://localhost");
    let db = Connection::open("db");
    let client = Client::connect("localhost");
}
"#;
    let found = work(source);
    assert_eq!(lines(&found), [3, 4, 5, 6, 7]);
    assert_eq!(
        found[0].message,
        "network call or client construction at import time ('let pg = PgPool::connect(\"postgres\");'); move it into a function the entrypoint calls"
    );
}

#[test]
fn flags_lazy_static_macro_work() {
    let source = r#"lazy_static! {
    static ref HTTP: Response = reqwest::blocking::get("https://example.com");
    static ref DB: Pool = PgPool::connect("postgres");
    static ref OUTPUT: ExitStatus = Command::new("tool").status();
}
"#;
    let found = work(source);
    assert_eq!(lines(&found), [2, 3, 4]);
    assert_eq!(found[2].severity, Severity::Error);
    assert!(
        found[2]
            .message
            .starts_with("thread or process start at import time ('")
    );
}

#[test]
fn allows_in_memory_initialization_and_ignored_macro_text() {
    let source = r#"static REGEX: LazyLock<Regex> = LazyLock::new(|| Regex::new("x").unwrap());
static SET: LazyLock<FxHashSet<u8>> = LazyLock::new(|| FxHashSet::from_iter([1, 2]));
static MATCHER: LazyLock<AhoCorasick> = LazyLock::new(|| AhoCorasick::new(["x"]));
static VECTOR: LazyLock<Vec<u8>> = LazyLock::new(|| Vec::new());
static LOCK: LazyLock<Mutex<u8>> = LazyLock::new(|| Mutex::new(0));
lazy_static! {
    // static ref FAKE: TcpStream = TcpStream::connect("localhost:80");
    static ref TEXT: &str = "reqwest::blocking::get(\"https://example.com\")";
    static ref REGEX: Regex = Regex::new("x").unwrap();
}
"#;
    assert!(work(source).is_empty());
}

#[test]
fn skips_test_scopes_and_test_files() {
    let source = r#"#[cfg(test)]
static TEST_STATIC: LazyLock<TcpStream> = LazyLock::new(|| TcpStream::connect("localhost:80"));
#[cfg(test)]
mod gated {
    static HTTP: LazyLock<Response> = LazyLock::new(|| reqwest::blocking::get("https://example.com"));
}
mod tests {
    static DB: LazyLock<Pool> = LazyLock::new(|| PgPool::connect("postgres"));
}
#[cfg(test)]
lazy_static! {
    static ref TEST_DB: Pool = PgPool::connect("postgres");
}
#[test]
#[ctor::ctor]
fn test_ctor() {
    PgPool::connect("postgres");
}
"#;
    assert!(work(source).is_empty());
    let parsed = parse(
        "tests/lib.rs",
        "static HTTP: LazyLock<Response> = LazyLock::new(|| reqwest::blocking::get(\"https://example.com\"));\n",
        true,
    );
    assert!(check_import_time_work(&parsed).is_empty());
}

#[test]
fn skips_local_statics_and_nested_deferred_work() {
    let source = r#"fn deferred() {
    static LOCAL: LazyLock<Response> = LazyLock::new(|| reqwest::blocking::get("https://example.com"));
    reqwest::blocking::get("https://example.com");
}
static OUTER: LazyLock<()> = LazyLock::new(|| {
    let nested = || reqwest::blocking::get("https://example.com");
});
"#;
    assert!(work(source).is_empty());
}

#[test]
fn flags_lazy_static_macro_work_with_whitespace_or_comments_before_bang() {
    let source = r#"lazy_static ! {
    static ref HTTP: Response = reqwest::blocking::get("https://example.com");
}
lazy_static /* comment */ ! {
    static ref OUTPUT: ExitStatus = Command::new("tool").status();
}
"#;
    let found = work(source);
    assert_eq!(lines(&found), [2, 5]);
}

#[test]
fn requires_a_supported_module_initializer() {
    let plain_static = "static CLIENT: Client = Client::new().get(\"https://example.com\");\n";
    assert!(work(plain_static).is_empty());
    assert!(work("fn load() { reqwest::blocking::get(\"https://example.com\"); }\n").is_empty());
    let nested = "mod service {\n    static DB: LazyLock<Pool> = LazyLock::new(|| PgPool::connect(\"postgres\"));\n}\n";
    assert_eq!(lines(&work(nested)), [2]);
}
