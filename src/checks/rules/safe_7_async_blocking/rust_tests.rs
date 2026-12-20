use super::CHECK;
use crate::checks::boundaries::execution_a::common::{assert_lines, parse};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::Language;

fn findings(source: &str) -> Vec<Finding> {
    (CHECK.run)(&parse("src/work.rs", Language::Rust, source))
}

#[test]
fn reports_imported_aliases_and_grouped_blocking_calls_in_async() {
    let source = r#"
use std::{
    fs::{self, read_to_string as load_text},
    process::Command as Cmd,
    thread::{self as th, sleep as pause},
};
use reqwest::blocking::get as sync_get;

async fn handler(path: &str, url: &str) {
    pause(d);
    th::sleep(d);
    fs::read(path);
    load_text(path);
    Cmd::new("ls");
    sync_get(url);
}
"#;
    assert_lines(&findings(source), [10, 11, 12, 13, 14, 15], Severity::Error);
}

#[test]
fn respects_shadowing_async_imports_and_in_memory_fs_builders() {
    let source = r#"
use std::thread::sleep;
use std::fs::{self, File};
use tokio::fs::read;

async fn shadowed_param(sleep: fn(u64), path: &str) {
    sleep(1);
    read(path).await;
    let _ = File::options();
    let _ = fs::OpenOptions::new();
    let _ = fs::DirBuilder::new();
}

async fn shadowed_local() {
    let sleep = |_: u64| {};
    sleep(1);
}
"#;
    assert!(findings(source).is_empty());
}

#[test]
fn reports_tokio_runtime_creation_and_block_on_in_async() {
    let source = r#"
use tokio::runtime::{Builder as RtBuilder, Handle, Runtime};

async fn bad(handle: &Handle) {
    let rt = Runtime::new().unwrap();
    rt.block_on(async {});
    let _ = RtBuilder::new_current_thread().build();
    let _ = tokio::runtime::Builder::new_multi_thread().build();
    Handle::current().block_on(async {});
    handle.block_on(async {});
    futures::executor::block_on(async {});
}
"#;
    assert_lines(&findings(source), [5, 6, 7, 8, 9, 10, 11], Severity::Error);
}

#[test]
fn exempts_sync_contexts_spawn_blocking_and_unrelated_block_on() {
    let source = r#"
use tokio::runtime::{Handle, Runtime};

fn sync_entry() {
    let rt = Runtime::new().unwrap();
    rt.block_on(async {});
    std::thread::sleep(d);
}

async fn offloaded() {
    tokio::task::spawn_blocking(|| {
        Handle::current().block_on(async {});
        std::fs::read("a");
    });
    let sync_cb = || std::thread::sleep(d);
    let _ = sync_cb;
}

struct Custom;
impl Custom {
    fn block_on(&self) {}
}
async fn custom_method(c: Custom) {
    c.block_on();
}
"#;
    assert!(findings(source).is_empty());
}

#[test]
fn handles_lifetime_refs_latest_runtime_shadow_field_block_on_and_permissions() {
    let source = r#"
use std::fs::Permissions;
use tokio::runtime::{Handle, Runtime};

async fn lifetime_and_shadow<'a>(h: &'a Handle, rt_ref: &'a mut Runtime, s: &Holder) {
    h.block_on(async {});
    rt_ref.block_on(async {});
    let rt = Handle::current();
    let rt = Custom;
    rt.block_on();
    s.custom.block_on();
    let _ = Permissions::from_mode(0o644);
}
"#;
    assert_lines(&findings(source), [6, 7], Severity::Error);
}
