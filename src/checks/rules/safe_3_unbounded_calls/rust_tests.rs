use super::CHECK;
use crate::checks::boundaries::execution_a::common::{assert_lines, parse};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::Language;

fn findings(source: &str) -> Vec<Finding> {
    (CHECK.run)(&parse("src/client.rs", Language::Rust, source))
}

#[test]
fn reports_reqwest_aliases_defaults_and_builders_without_timeout() {
    let source = r#"
use reqwest::{Client as HttpClient, ClientBuilder, get as fetch};

async fn bad(url: &str) {
    let _ = HttpClient::new();
    let _ = HttpClient::default();
    let _ = fetch(url).await;
    let _ = HttpClient::builder().user_agent("app").build();
    let _ = ClientBuilder::new().build();
}
"#;
    assert_lines(&findings(source), [5, 6, 7, 8, 9], Severity::Error);
}

#[test]
fn reports_ureq_and_tcp_connect_without_deadlines() {
    let source = r#"
use std::net::TcpStream;
use tokio::net::TcpStream as AsyncTcp;
use ureq::{Agent, AgentBuilder, get as uget};

async fn bad(url: &str, addr: &str) {
    let _ = Agent::new();
    let _ = AgentBuilder::new().user_agent("app").build();
    let _ = uget(url).call();
    let _ = TcpStream::connect(addr);
    let _ = AsyncTcp::connect(addr).await;
}
"#;
    assert_lines(&findings(source), [7, 8, 9, 10, 11], Severity::Error);
}

#[test]
fn exempts_configured_timeouts_tokio_timeout_wrappers_and_shadowing() {
    let source = r#"
use std::net::TcpStream;
use tokio::net::TcpStream as AsyncTcp;
use tokio::time::timeout;
use reqwest::{Client, get};
use ureq::{AgentBuilder, get as uget};

async fn good(url: &str, addr: &str, dur: std::time::Duration) {
    let _ = Client::builder().timeout(dur).build();
    let _ = Client::builder().connect_timeout(dur).build();
    let mut builder = Client::builder();
    builder = builder.timeout(dur);
    let _ = builder.build();
    let _ = timeout(dur, get(url)).await;
    let _ = timeout(dur, AsyncTcp::connect(addr)).await;
    let _ = TcpStream::connect_timeout(&addr.parse().unwrap(), dur);
    let _ = AgentBuilder::new().timeout(dur).build();
    let _ = uget(url).timeout(dur).call();
}

fn shadowed() {
    let get = |_: &str| {};
    get("https://example.com");
}
"#;
    assert!(findings(source).is_empty());
}

#[test]
fn evaluates_post_terminal_chains_turbofish_and_ureq_send_methods() {
    let source = r#"
use reqwest::Client;
use ureq::{AgentBuilder, post};

fn bad(url: &str, body: &str) -> Result<(), Box<dyn std::error::Error>> {
    let _ = Client::builder().build().unwrap();
    let _ = Client::builder().build().map_err(|e| e)?.get(url);
    let _ = AgentBuilder::new().build().context("agent")?;
    let _ = post(url).send_string(body).context("post")?;
    let _ = post(url).send_json(body)?;
    let _ = post(url).send_bytes(body.as_bytes())?;
    let _ = post(url).send_form(&[("k", "v")])?;
    let _ = post(url).send(body.as_bytes())?;
    let _ = ureq::get(url).call::<_>()?;
    Ok(())
}
"#;
    assert_lines(&findings(source), 6..=14, Severity::Error);
}
