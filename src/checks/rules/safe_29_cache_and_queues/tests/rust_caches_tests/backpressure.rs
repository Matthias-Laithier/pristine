use super::{assert_errors, rust};
use crate::checks::boundaries::backend::test_support::lines;

const EXTENDED_BACKPRESSURE_POSITIVE: &str = r#"use futures::{StreamExt, channel::mpsc};
use flume::bounded;
use moka::future::Cache;
use lru::LruCache;
use cached::UnboundCache;
use axum::body::to_bytes;
use axum::extract::DefaultBodyLimit;
use redis::Commands;
async fn bad(stream: S, body: B, mut conn: redis::Connection) {
    let _ = kanal::unbounded::<i32>();
    let _ = kanal::unbounded_async::<i32>();
    let _ = loole::unbounded::<i32>();
    let _ = smol::channel::unbounded::<i32>();
    let _ = async_std::channel::unbounded::<i32>();
    let _ = mpsc::unbounded::<i32>();
    let _ = tokio::sync::mpsc::channel::<i32>(usize::MAX);
    let _ = tokio::sync::broadcast::channel::<i32>(usize::MAX);
    let _ = futures::channel::mpsc::channel::<i32>(usize::MAX);
    let _ = futures_channel::mpsc::channel::<i32>(usize::MAX);
    let _ = flume::bounded::<i32>(usize::MAX);
    let _ = bounded::<i32>(usize::MAX);
    let _ = Cache::<String, String>::builder().name("users").build();
    let _ = moka::sync::Cache::builder().build();
    let _ = LruCache::<String, String>::unbounded();
    let _ = UnboundCache::<String, String>::new();
    let _ = stream.buffered(usize::MAX);
    let _ = stream.buffer_unordered(usize::MAX);
    let _ = to_bytes(body, usize::MAX).await;
    let _ = DefaultBodyLimit::disable();
    let _ = conn.keys("user:*");
    let _ = conn.keys("session:?");
}
"#;

const EXTENDED_BACKPRESSURE_NEGATIVE: &str = r#"use futures::StreamExt;
use moka::future::Cache;
use std::time::Duration;
use axum::body::to_bytes;
use axum::extract::DefaultBodyLimit;
use tower_http::limit::RequestBodyLimitLayer;
#[cached(ty = "SizedCache<String, i32>", create = "{ SizedCache::with_size(100) }")]
fn custom_bounded(key: String) -> i32 { 0 }
async fn good(stream: S, body: B) {
    let _ = kanal::bounded::<i32>(32);
    let _ = loole::bounded::<i32>(16);
    let _ = Cache::<String, String>::new(1_000);
    let _ = Cache::<String, String>::builder().max_capacity(1_000).build();
    let _ = Cache::<String, String>::builder().time_to_live(Duration::from_secs(60)).build();
    let _ = Cache::<String, String>::builder().time_to_idle(Duration::from_secs(60)).build();
    let _ = Cache::<String, String>::builder().expire_after(MyExpiry).build();
    let b = Cache::<String, String>::builder();
    let _ = b.build();
    let _ = stream.buffered(16);
    let _ = stream.buffer_unordered(32);
    let _ = to_bytes(body, 1024 * 1024).await;
    let _ = DefaultBodyLimit::max(1024 * 1024);
    let _ = DefaultBodyLimit::disable();
    let _ = RequestBodyLimitLayer::new(1024 * 1024);
}
"#;

const TEST_ONLY_BACKPRESSURE_IMPORTS: &str = r#"#[cfg(test)]
mod tests {
    use futures::StreamExt;
    use flume::bounded;
}
fn prod(stream: S) {
    let _ = stream.buffered(usize::MAX);
    let _ = bounded::<i32>(usize::MAX);
}
"#;

const ALIASED_AND_GLOB_BACKPRESSURE: &str = r#"use flume::bounded as make_chan;
use redis::cmd as rcmd;
fn bounded(_: usize) {}
fn run(mut conn: redis::Connection) {
    let _ = bounded(usize::MAX);
    let _ = make_chan::<i32>(usize::MAX);
    let _ = rcmd("KEYS").query(&mut conn);
}
"#;

#[test]
fn safe_29_rust_covers_extended_channels_caches_streams_and_axum_body_limits() {
    let findings = rust(EXTENDED_BACKPRESSURE_POSITIVE);
    assert_eq!(
        lines(&findings),
        [
            10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31
        ]
    );
    assert_errors(&findings);
    assert!(rust(EXTENDED_BACKPRESSURE_NEGATIVE).is_empty());
    assert!(rust(TEST_ONLY_BACKPRESSURE_IMPORTS).is_empty());
    assert_eq!(lines(&rust(ALIASED_AND_GLOB_BACKPRESSURE)), [6, 7]);
}
