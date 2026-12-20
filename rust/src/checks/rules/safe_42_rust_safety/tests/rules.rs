use super::{assert_messages, check_rust, lines, rust};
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
    let g = read_file().unwrap_or_default();
    a + b + c + d + e.unwrap_or(0) + f.unwrap_or(0) + g
}
"#;
    let findings = rust(source);
    assert_eq!(lines(&findings), [2, 3, 6, 7]);
    assert_messages(
        &findings,
        &[
            (0, "`.unwrap()`"),
            (1, "`.expect()`"),
            (2, "`.expect_err()`"),
            (3, "`.unwrap_err()`"),
        ],
    );
}

#[test]
fn flags_panic_unreachable_and_dbg_macros_only() {
    let source = r#"fn run(flag: bool) {
    if flag { panic!("boom"); }
    dbg!(flag);
    std::panic!("std path");
    unreachable!();
    std::unreachable!("std unreachable");
    core::unreachable!("core unreachable");
    custom::unreachable!("custom macro");
    let _ = matches!(flag, true);
}
"#;
    let findings = rust(source);
    assert_eq!(lines(&findings), [2, 3, 4, 5, 6, 7]);
    assert_messages(
        &findings,
        &[
            (0, "`panic!`"),
            (1, "`dbg!`"),
            (2, "`panic!`"),
            (3, "`unreachable!`"),
            (4, "`unreachable!`"),
            (5, "`unreachable!`"),
        ],
    );
}

#[test]
fn flags_panics_and_unwraps_inside_known_macros_conservatively() {
    let source = r#"fn report(item: Result<u8, u8>) {
    println!("{}", item.unwrap());
    eprintln!("{}", item.expect("val"));
    let _ = format!("{}", item.unwrap_err());
    let _ = vec![item.expect_err("err")];
    println!("{}", panic!("boom"));
    tracing::info!("{}", unreachable!());
    log::warn!("{}", std::panic!("logged"));
    std::println!("{}", format!("{}", item.unwrap()));
    assert!(item.unwrap() > 0);
}
"#;
    let findings = rust(source);
    assert_eq!(lines(&findings), [2, 3, 4, 5, 6, 7, 8, 9, 10]);
    assert_messages(
        &findings,
        &[
            (0, "`.unwrap()`"),
            (1, "`.expect()`"),
            (2, "`.unwrap_err()`"),
            (3, "`.expect_err()`"),
            (4, "`panic!`"),
            (5, "`unreachable!`"),
            (6, "`panic!`"),
            (7, "`.unwrap()`"),
            (8, "`.unwrap()`"),
        ],
    );
}

#[test]
fn ignores_strings_safe_methods_and_unknown_macros() {
    let source = r#"fn clean(item: Result<u8, u8>) {
    println!("call .unwrap() or panic!() or unreachable!()");
    println!("{}", item.unwrap_or(0));
    let _ = stringify!(item.unwrap());
    let _ = quote!(panic!("boom"));
    let _ = custom_dsl!(item.unwrap(), unreachable!());
    println!("{}", stringify!(item.unwrap()));
    println!("{}", stringify!(panic!("boom")));
    println!("{}", crate::panic!("custom"));
    println!("{}", self::unreachable!());
    println!("{}", super::dbg!(item));
}
"#;
    assert!(rust(source).is_empty());
}

#[test]
fn ignores_comments_in_unwrap_and_expect_arity() {
    let source = r#"fn commented() -> u8 {
    let a = read_file().unwrap(/* ok */);
    let b = read_file().expect(/* reason */ "file");
    let c = read_file().unwrap_err(/* err */);
    let d = read_file().expect_err("want" /* err */);
    a + b + c + d
}
"#;
    let findings = rust(source);
    assert_eq!(lines(&findings), [2, 3, 4, 5]);
    assert_messages(
        &findings,
        &[
            (0, "`.unwrap()`"),
            (1, "`.expect()`"),
            (2, "`.unwrap_err()`"),
            (3, "`.expect_err()`"),
        ],
    );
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
