use super::CHECK;
use crate::checks::boundaries::execution_a::common::{assert_lines, parse};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::Language;

fn findings(source: &str) -> Vec<Finding> {
    (CHECK.run)(&parse("src/client.rs", Language::Rust, source))
}

#[test]
fn absolute_reqwest_call_bypasses_local_module_shadowing() {
    let source =
        "mod reqwest {}\nfn run() {\n    let _ = ::reqwest::Client::new();\n    let _ = reqwest::Client::new();\n}";
    assert_lines(&findings(source), [3], Severity::Error);
}

#[test]
fn exempts_local_async_block_and_future_passed_to_tokio_timeout() {
    let source = r#"
use tokio::net::TcpStream;
use tokio::time::timeout;

async fn good(addr: &str, url: &str, dur: std::time::Duration) {
    let connect_fut = async { TcpStream::connect(addr).await };
    let _ = timeout(dur, connect_fut).await;
    let req_fut = reqwest::get(url);
    let _ = timeout(dur, req_fut).await;
    let _ = reqwest::Client::builder().timeout(dur).build().unwrap();
    let _ = ureq::post(url).timeout(dur).send_string("hi").unwrap();
    let nested = async {
        let stream = TcpStream::connect(addr).await?;
        Ok::<_, std::io::Error>(stream)
    };
    let _ = timeout(dur, /*connect*/ nested).await;
    let rebind = TcpStream::connect(addr);
    let rebind = timeout(/*dur*/ dur, (/*x*/ rebind)).await;
    let _ = rebind;
}
"#;
    assert!(findings(source).is_empty());
}

#[test]
fn does_not_exempt_unbounded_connect_inside_nested_closure_within_timed_out_future() {
    let closure_escape = r#"
use tokio::net::TcpStream;
use tokio::time::timeout;

async fn bad(addr: &str, dur: std::time::Duration) {
    let fut = async {
        let _cb = || async { TcpStream::connect(addr).await };
    };
    let _ = timeout(dur, fut).await;
    let _ = timeout(dur, async {
        let _cb = || async { TcpStream::connect(addr).await };
    }).await;
    let shadowed = TcpStream::connect(addr);
    let _ = shadowed.await;
    let shadowed = other();
    let _ = timeout(dur, shadowed).await;
}
"#;
    assert_lines(&findings(closure_escape), [7, 11, 13], Severity::Error);
}

#[test]
fn requires_real_lexical_binding_for_local_timeout_exemption() {
    let source = r#"
use tokio::net::TcpStream;
use tokio::time::timeout;

async fn bad(addr: &str, dur: std::time::Duration, maybe: Option<()>) {
    let a = TcpStream::connect(addr);
    let (a, _) = other();
    let _ = timeout(dur, a).await;
    let b = TcpStream::connect(addr);
    if let Some(b) = maybe { let _ = timeout(dur, b).await; }
    let c = TcpStream::connect(addr);
    let _ = { let c = other(); timeout(dur, c).await };
    let d = TcpStream::connect(addr);
    let _ = || async { timeout(dur, d).await };
    let e = TcpStream::connect(addr);
    fn inner(dur: std::time::Duration, e: ()) { let _ = timeout(dur, e); }
}
"#;
    assert_lines(&findings(source), [6, 9, 11, 13, 15], Severity::Error);
}

#[test]
fn reports_shorthand_struct_and_let_chain_shadows() {
    let shadowed = r#"
use tokio::net::TcpStream;
use tokio::time::timeout;

async fn bad(addr: &str, dur: std::time::Duration, cond: bool, opt: Option<()>) {
    let a = TcpStream::connect(addr);
    let S { mut a } = other();
    let _ = timeout(dur, a).await;
    let b = TcpStream::connect(addr);
    if cond && let Some(b) = opt { let _ = timeout(dur, b).await; }
    let c = TcpStream::connect(addr);
    if let Some(c) = opt && cond { let _ = timeout(dur, c).await; }
}
"#;
    assert_lines(&findings(shadowed), [6, 9, 11], Severity::Error);
}

#[test]
fn preserves_rhs_let_chains_and_match_guard_references() {
    let unshadowed = r#"
use tokio::net::TcpStream;
use tokio::time::timeout;

async fn good(addr: &str, dur: std::time::Duration, opt: Option<usize>) {
    let a = TcpStream::connect(addr);
    if let Ok(a) = timeout(dur, a).await { let _ = a; }
    let b = TcpStream::connect(addr);
    if let Ok(_) = timeout(dur, b).await && let Some(b) = opt { let _ = b; }
    let c = TcpStream::connect(addr);
    match opt {
        Some(v) if v == c_flag(&c) => { let _ = timeout(dur, c).await; }
        _ => {}
    }
}
"#;
    assert!(findings(unshadowed).is_empty());
}
