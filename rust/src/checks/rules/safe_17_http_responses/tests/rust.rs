use super::super::check_http_responses;
use crate::checks::boundaries::execution_a::common;
use crate::reports::findings::Severity::Error;
use crate::syntax::Language;

fn run(source: &str) -> Vec<crate::reports::findings::Finding> {
    run_path("src/client.rs", source)
}

fn run_path(path: &str, source: &str) -> Vec<crate::reports::findings::Finding> {
    check_http_responses(&common::parse(path, Language::Rust, source))
}

#[test]
fn flags_unchecked_chained_response_body_reads() {
    let source = r#"use reqwest::Client;
async fn load(client: Client, url: &str) -> Result<(), reqwest::Error> {
    client.get(url).send().await?.json::<Value>().await?;
    reqwest::get(url).await?.text().await?;
    Ok(())
}
"#;
    let found = run(source);
    common::assert_lines(&found, [3, 4], Error);
    assert_eq!(
        found[0].message,
        "reads HTTP response '.json()' without checking status; check 'error_for_status()' or 'status()' before reading the response body"
    );
    let local = r#"async fn load(url: &str) -> Result<(), reqwest::Error> {
    let client = reqwest::Client::new();
    client.get(url).send().await?.bytes().await?;
    Ok(())
}
"#;
    common::assert_lines(&run(local), [3], Error);
}

#[test]
fn flags_unchecked_bound_response_body_reads() {
    let source = r#"async fn load(client: &reqwest::Client, url: &str) -> Result<(), reqwest::Error> {
    let resp = client.get(url).send().await?;
    resp.text().await?;
    let other = reqwest::get(url).await?;
    other.bytes().await?;
    Ok(())
}
"#;
    let found = run(source);
    common::assert_lines(&found, [3, 5], Error);
    assert_eq!(
        found[0].message,
        "reads 'resp.text()' without checking 'resp.error_for_status()' or 'resp.status()'; check 'error_for_status()' or 'status()' before reading the response body"
    );
}

#[test]
fn exempts_status_checked_responses() {
    let source = r#"async fn load(client: &reqwest::Client, url: &str) -> Result<(), reqwest::Error> {
    let resp = client.get(url).send().await?;
    if !resp.status().is_success() {
        return Ok(());
    }
    resp.text().await?;
    client.get(url).send().await?.error_for_status()?.json().await?;
    let checked = client.get(url).send().await?;
    checked.bytes().await?;
    checked.error_for_status()?;
    Ok(())
}
"#;
    assert!(run(source).is_empty());
}

#[test]
fn ignores_non_reqwest_send_methods() {
    let unrelated = r#"async fn flush(client: Queue) -> Result<(), Error> {
    client.get(url).send().await?.json().await?;
    Ok(())
}
"#;
    assert!(run(unrelated).is_empty());
    let mixed = r#"use reqwest::Client;
async fn queue(client: Queue, url: &str) -> Result<(), reqwest::Error> {
    client.get(url).send().await?.json().await?;
    Ok(())
}
async fn real(client: Client, url: &str) -> Result<(), reqwest::Error> {
    reqwest::get(url).await?.text().await?;
    Ok(())
}
"#;
    common::assert_lines(&run(mixed), [7], Error);
}

#[test]
fn exempts_rust_test_scopes_and_test_files() {
    let source = r#"#[cfg(test)]
mod configured {
    use reqwest::Client;
    async fn bad(client: Client, url: &str) {
        client.get(url).send().await?.json().await?;
    }
}
mod tests {
    use reqwest::Client;
    async fn bad(client: Client, url: &str) {
        client.get(url).send().await?.json().await?;
    }
}
#[tokio::test]
async fn attributed(url: &str) {
    reqwest::get(url).await?.text().await?;
}
"#;
    assert!(run(source).is_empty());
    let test_file = r#"async fn bad(url: &str) {
    reqwest::get(url).await?.text().await?;
}
"#;
    assert!(run_path("tests/client.rs", test_file).is_empty());
}
