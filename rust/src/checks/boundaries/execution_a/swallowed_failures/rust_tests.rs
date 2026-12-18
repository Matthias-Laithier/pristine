use super::super::common::parse;
use super::CHECK;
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
