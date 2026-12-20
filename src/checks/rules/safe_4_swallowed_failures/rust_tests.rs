use super::CHECK;
use crate::checks::boundaries::execution_a::common::parse;
use crate::reports::findings::Finding;
use crate::syntax::Language;

fn findings(source: &str) -> Vec<Finding> {
    (CHECK.run)(&parse("src/lib.rs", Language::Rust, source))
}

#[test]
fn infallible_fmt_write_macros_are_not_reported() {
    let source = concat!(
        "use std::fmt::Write; ",
        "fn f(buf: &mut String) { write!(buf, \"hi\").ok(); write!(&mut buf, \"hi\").ok(); ",
        "writeln!(buf, \"hi\").ok(); }"
    );
    assert!(findings(source).is_empty());
}

#[test]
fn io_write_macros_are_reported() {
    let source = "use std::io::Write; fn f(file: &mut File) { writeln!(file, \"hi\").ok(); }";
    assert_eq!(findings(source).len(), 1);
}

#[test]
fn stderr_write_macros_are_reported() {
    let source = concat!(
        "use std::fmt::Write; ",
        "fn f() { writeln!(io::stderr().lock(), \"err\").ok(); }"
    );
    assert_eq!(findings(source).len(), 1);
}

#[test]
fn fmt_write_calls_are_exempt_but_real_results_are_not() {
    let fmt = concat!(
        "use std::fmt::Write; ",
        "fn f(buf: &mut String) { std::fmt::write(&mut buf, format_args!(\"hi\")).ok(); ",
        "core::fmt::write(&mut buf, format_args!(\"hi\")).ok(); }"
    );
    assert!(findings(fmt).is_empty());
    assert_eq!(findings("fn f() { tx.send(x).ok(); work().ok(); }").len(), 2);
}

#[test]
fn fmt_import_does_not_override_io_import_or_fallible_destinations() {
    let io = concat!(
        "use std::fmt::Write; use std::io::Write; ",
        "fn f(buf: &mut String) { write!(buf, \"hi\").ok(); }"
    );
    assert_eq!(findings(io).len(), 1);
    let stream = concat!(
        "use std::fmt::Write; ",
        "fn f(stream: &mut String) { write!(stream, \"hi\").ok(); }"
    );
    assert_eq!(findings(stream).len(), 1);
}

#[test]
fn let_underscore_and_drop_of_known_fallible_results_are_reported() {
    let source = r#"
use std::fs::{self, remove_file as rm, write as save};
use std::mem::drop as discard;
use std::process::Command;
async fn work(p: &str, d: &[u8]) {
    let _ = std::fs::write(p, d);
    let _ = fs::remove_file(p);
    let _ = save(p, d);
    let _ = rm(p);
    let _ = tokio::fs::write(p, d).await;
    let _ = Command::new("ls").status();
    drop(std::fs::write(p, d));
    discard(fs::remove_file(p));
    std::mem::drop(std::fs::File::create(p));
}
"#;
    let found = findings(source);
    let lines: Vec<usize> = found.iter().map(|f| f.line).collect();
    assert_eq!(lines, vec![6, 7, 8, 9, 10, 11, 12, 13, 14]);
}

#[test]
fn drop_impl_cleanup_exemptions_are_not_reported() {
    let source = r#"
use std::fs;
struct Guard(String);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        drop(std::fs::remove_dir_all(&self.0));
    }
}
"#;
    assert!(findings(source).is_empty());
}

#[test]
fn rollback_cleanup_and_non_fallible_calls_are_not_reported() {
    let source = r#"
use std::fs;
fn rollback(p: &str, res: Result<(), ()>) -> Result<(), ()> {
    if res.is_err() { let _ = fs::remove_file(p); }
    if let Err(_) = res { let _ = fs::remove_dir(p); }
    match res { Ok(()) => {} Err(e) => { let _ = fs::remove_file(p); return Err(e); } }
    res.inspect_err(|_| { let _ = fs::remove_file(p); })?;
    let _ = std::fs::write(p, b"x").inspect_err(|e| log(e));
    let _ = std::fs::DirBuilder::new();
    let _ = std::fs::OpenOptions::new();
    let _ = unknown_call();
    Ok(())
}
"#;
    assert!(findings(source).is_empty());
}

#[test]
fn write_inside_drop_is_still_reported_and_shadowing_is_respected() {
    let source = r#"
use std::fs::write;
struct Bad(String);
impl Drop for Bad {
    fn drop(&mut self) {
        let _ = write(&self.0, b"x");
    }
}
fn shadowed() {
    let write = |_: &str, _: &[u8]| {};
    let _ = write("a", b"b");
    let drop = |_: ()| {};
    drop(std::fs::write("a", b"b"));
}
"#;
    let found = findings(source);
    let lines: Vec<usize> = found.iter().map(|f| f.line).collect();
    assert_eq!(lines, vec![6]);
}

#[test]
fn cleanup_functions_exempt_removals_but_not_writes() {
    let source = r#"
use std::fs;
struct Guard(String);
impl Drop for Guard {
    fn drop(&mut self) {
        fs::remove_file(&self.0).ok();
        let _ = fs::remove_file(&self.0).with_context(|| "rm");
    }
}
fn run_cleanup_pass(p: &str) {
    let _ = fs::remove_file(p);
    let _ = fs::remove_dir_all(p).with_context(|| "rm");
}
fn do_clean_up_now(p: &str) {
    let _ = fs::remove_file(p);
    let _ = fs::write(p, b"x").with_context(|| "write");
}
"#;
    let found = findings(source);
    let lines: Vec<usize> = found.iter().map(|f| f.line).collect();
    assert_eq!(lines, vec![16]);
}
