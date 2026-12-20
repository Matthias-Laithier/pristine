use super::super::common::parse;
use super::{RustResolver, resolve_call, root_call};
use crate::syntax::Language;

fn resolved_calls(source: &str) -> Vec<Option<String>> {
    let parsed = parse("src/lib.rs", Language::Rust, source);
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .map(|call| resolve_call(&parsed, call))
        .collect()
}

#[test]
fn resolves_aliases_grouped_uses_and_self() {
    let source = r#"
use std::{
    fs::{self, read_to_string as read_str},
    thread::{self as th, sleep as pause},
};
fn f() {
    fs::write("a", "b");
    read_str("a");
    th::sleep(d);
    pause(d);
}
"#;
    assert_eq!(
        resolved_calls(source),
        vec![
            Some("std::fs::write".to_string()),
            Some("std::fs::read_to_string".to_string()),
            Some("std::thread::sleep".to_string()),
            Some("std::thread::sleep".to_string()),
        ]
    );
}

#[test]
fn respects_local_param_and_item_shadowing() {
    let source = concat!(
        "use std::thread::sleep;\nuse std::fs;\n",
        "fn with_param(sleep: fn(u64)) { sleep(1); }\n",
        "fn with_local() { let sleep = |_: u64| {}; sleep(1); }\n",
        "mod inner { use std::thread::sleep; fn sleep() {} fn call() { sleep(); ::std::thread::sleep(d); } }\n",
        "fn unshadowed() { fs::read(\"a\"); }\n",
    );
    assert_eq!(
        resolved_calls(source),
        vec![
            None,
            None,
            None,
            Some("std::thread::sleep".to_string()),
            Some("std::fs::read".to_string()),
        ]
    );
}

#[test]
fn identifies_drop_calls_and_respects_shadowing() {
    let source = r#"
use std::mem::drop as discard;
fn f() {
    drop(1);
    discard(2);
    std::mem::drop(3);
}
fn shadowed(drop: fn(i32)) {
    drop(4);
}
"#;
    let parsed = parse("src/lib.rs", Language::Rust, source);
    let resolver = RustResolver::new(&parsed);
    let flags: Vec<bool> = parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .map(|call| resolver.is_drop_call(call))
        .collect();
    assert_eq!(flags, vec![true, true, true, false]);
}

#[test]
fn distinguishes_value_shadowing_from_type_or_module_paths() {
    let source = r#"
use std::fs;
use reqwest::Client;
fn f(fs: &str) {
    let Client = 1;
    fs::read(fs);
    Client::new();
}
mod shadowed_mod {
    use std::fs;
    mod fs { pub fn read(_: &str) {} }
    fn g() { fs::read("a"); }
}
"#;
    assert_eq!(
        resolved_calls(source),
        vec![
            Some("std::fs::read".to_string()),
            Some("reqwest::Client::new".to_string()),
            None,
        ]
    );
}

#[test]
fn ignores_test_only_uses_and_preserves_relative_imports() {
    let source = r#"
#[cfg(test)]
use std::fs::read;
use self::tokio::spawn;
#[cfg(any(test, feature = "io"))]
use std::fs::write;
#[cfg(all(unix, test))]
use std::fs::copy;
fn f() {
    read("a");
    spawn(async {});
    write("a", "b");
    copy("a", "b");
}
"#;
    let parsed = parse("src/lib.rs", Language::Rust, source);
    let calls = parsed.nodes_of(&["call_expression"]);
    assert_eq!(resolve_call(&parsed, calls[0]), Some("read".to_string()));
    assert_eq!(resolve_call(&parsed, calls[1]), Some("self::tokio::spawn".to_string()));
    assert_eq!(resolve_call(&parsed, calls[2]).as_deref(), Some("std::fs::write"));
    assert_eq!(resolve_call(&parsed, calls[3]).as_deref(), Some("copy"));
}

#[test]
fn walks_through_turbofish_to_command_root() {
    let source = r#"fn f() { std::process::Command::new("ls").arg::<&str>("-l").status(); }"#;
    let parsed = parse("src/lib.rs", Language::Rust, source);
    let calls = parsed.nodes_of(&["call_expression"]);
    let status_call = calls
        .iter()
        .copied()
        .find(|c| parsed.node_text(*c).ends_with("status()"))
        .unwrap();
    let root = root_call(status_call).unwrap();
    assert_eq!(
        resolve_call(&parsed, root),
        Some("std::process::Command::new".to_string())
    );
}
