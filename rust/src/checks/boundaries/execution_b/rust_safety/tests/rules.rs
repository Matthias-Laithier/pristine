use super::super::super::tests::{assert_messages, check_rust, lines, rust};
use crate::reports::findings::Severity::Error;

const UNSAFE_CONSTRUCTS: &str = include_str!("fixtures/unsafe_constructs.rs.txt");

const MEMORY_FOOTGUNS: &str = include_str!("fixtures/memory_footguns.rs.txt");

const PROCESS_EXIT: &str = include_str!("fixtures/process_exit.rs.txt");

#[test]
fn flags_unsafe_constructs_in_production() {
    let findings = rust(UNSAFE_CONSTRUCTS);
    assert_eq!(lines(&findings), [1, 2, 3, 4, 6]);
    assert!(findings.iter().all(|finding| finding.severity == Error));
    assert!(findings.iter().all(|finding| finding.check_id == "SAFE-42"));
    assert_messages(
        &findings,
        &[
            (0, "unsafe impl"),
            (1, "unsafe trait"),
            (2, "unsafe fn"),
            (3, "allow(unsafe_code)"),
            (4, "unsafe` block"),
        ],
    );
}

#[test]
fn flags_inner_allow_unsafe_attribute() {
    let findings = rust("#![allow(unsafe_code)]\nfn clean() {}\n");
    assert_eq!(lines(&findings), [1]);
    assert_messages(&findings, &[(0, "allow(unsafe_code)")]);
}

#[test]
fn flags_unwrap_and_expect_but_not_safe_alternatives() {
    let source = r#"fn load() -> u8 {
    let a = read_file().unwrap();
    let b = read_file().expect("file");
    let c = read_file().unwrap_or(0);
    let d = read_file().unwrap_or_else(|_| 0);
    let e = read_file().expect_err("want error");
    let f = read_file().unwrap_err();
    a + b + c + d + e.unwrap_or(0) + f.unwrap_or(0)
}
"#;
    let findings = rust(source);
    assert_eq!(lines(&findings), [2, 3]);
    assert_messages(&findings, &[(0, "`.unwrap()`"), (1, "`.expect()`")]);
}

#[test]
fn flags_panic_and_dbg_macros_only() {
    let source = r#"fn run(flag: bool) {
    if flag { panic!("boom"); }
    dbg!(flag);
    std::panic!("std path");
    let _ = matches!(flag, true);
}
"#;
    let findings = rust(source);
    assert_eq!(lines(&findings), [2, 3, 4]);
    assert_messages(&findings, &[(0, "`panic!`"), (1, "`dbg!`"), (2, "`panic!`")]);
}

#[test]
fn flags_memory_and_unchecked_footguns() {
    let findings = rust(MEMORY_FOOTGUNS);
    assert_eq!(lines(&findings), [2, 3, 4, 5, 6, 7, 8, 9, 10]);
    assert_messages(
        &findings,
        &[
            (0, "`transmute`"),
            (1, "`mem::forget`"),
            (3, "`mem::zeroed`"),
            (5, "`Box::leak`"),
            (8, "`_unchecked`"),
        ],
    );
}

#[test]
fn flags_mutable_statics() {
    let findings = rust("static mut COUNTER: u32 = 0;\nstatic LIMIT: u32 = 10;\nconst MAX: u32 = 3;\n");
    assert_eq!(lines(&findings), [1]);
    assert_messages(&findings, &[(0, "`static mut`")]);
}

#[test]
fn flags_process_exit_only_outside_binaries() {
    assert_eq!(lines(&rust(PROCESS_EXIT)), [2, 3]);
    for path in ["src/main.rs", "src/bin/tool.rs", "bin/runner.rs"] {
        assert!(check_rust(path, PROCESS_EXIT).is_empty(), "{path}");
    }
}

#[test]
fn binary_paths_still_flag_panics() {
    let source = "fn main() {\n    run().unwrap();\n}\n";
    assert_eq!(lines(&check_rust("src/main.rs", source)), [2]);
}
