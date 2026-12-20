use super::CHECK;
use crate::checks::boundaries::execution_a::common::{line_numbers, parse};
use crate::reports::findings::Finding;
use crate::syntax::Language;

const JOIN: &str = r#"use futures::future::join_all;
async fn run(items: Vec<Item>) {
    join_all(items.iter().map(|item| async move { work(item).await })).await;
}
"#;

const TRY_JOIN: &str = r#"async fn run(items: Vec<Item>) {
    futures::future::try_join_all(items.into_iter().map(|item| work(item))).await;
}
"#;

const SPAWN: &str = r#"use tokio::task::JoinSet;
async fn run(items: Vec<Item>) {
    let mut set = JoinSet::new();
    for item in items {
        set.spawn(async move { work(item).await });
    }
}
"#;

const TOKIO_SPAWN: &str = r#"async fn run(items: Vec<Item>) {
    for item in items {
        tokio::spawn(async move { work(item).await });
    }
}
"#;

const FIXED: &str = r#"async fn run() {
    join_all([a, b, c, d]).await;
    try_join_all((a, b)).await;
    join_all(vec![a, b]).await;
    join_all(0..4).await;
}
"#;

const SEMAPHORE: &str = r#"async fn run(items: Vec<Item>) {
    let semaphore = Semaphore::new(8);
    join_all(items.iter().map(|item| async move {
        let _permit = semaphore.acquire_owned().await;
        work(item).await
    })).await;
}
"#;

const BOUNDED_STREAMS: &str = r#"async fn join(items: Vec<Item>) {
    join_all(items.iter().map(|item| work(item)).buffer_unordered(8)).await;
}
async fn spawn(items: Vec<Item>) {
    let mut set = JoinSet::new();
    for chunk in items.chunks(8) {
        set.spawn(async move { work(chunk).await });
    }
}
"#;

const RAYON: &str = r#"async fn run(items: Vec<Item>) {
    let mut set = JoinSet::new();
    join_all(items.par_iter().map(|item| work(item))).await;
    for item in items.into_par_iter() {
        set.spawn(async move { work(item).await });
    }
}
"#;

const TEST_SCOPES: &str = r#"#[cfg(test)]
mod gated {
    async fn run(items: Vec<Item>) {
        join_all(items.iter().map(|item| work(item))).await;
    }
}
mod tests {
    async fn run(items: Vec<Item>) {
        join_all(items.iter().map(|item| work(item))).await;
    }
}
#[test]
fn test_run() {
    join_all(items.iter().map(|item| work(item))).await;
}
"#;

const RANGES: &str = r#"async fn run(items: Vec<Item>) {
    for item in 0..4 {
        tokio::spawn(async move { work(item).await });
    }
    for item in 0..items.len() {
        tokio::spawn(async move { work(item).await });
    }
    while let Some(item) = items.iter().next() {
        tokio::spawn(async move { work(item).await });
    }
}
"#;

const LIMITER_SCOPE: &str = r#"async fn bounded() {
    let _semaphore = Semaphore::new(8);
}
async fn unbounded(items: Vec<Item>) {
    join_all(items.iter().map(|item| work(item))).await;
}
"#;

const UNRELATED_CALLS: &str = r#"async fn run(items: Vec<Item>) {
    let mut set = JoinSet::new();
    let mut worker = Worker::new();
    other::join_all(items.iter().map(|item| work(item))).await;
    spawn(async { work().await });
    for item in items {
        worker.spawn(async move { work(item).await });
    }
}
"#;

fn run(path: &str, source: &str) -> Vec<Finding> {
    let parsed = parse(path, Language::Rust, source);
    (CHECK.run)(&parsed)
}

fn lines(source: &str) -> Vec<usize> {
    line_numbers(&run("src/lib.rs", source))
}

#[test]
fn reports_dynamic_join_all_and_try_join_all() {
    assert_eq!(lines(JOIN), [3]);
    assert_eq!(lines(TRY_JOIN), [2]);
}

#[test]
fn reports_join_set_and_tokio_spawns_in_collection_loops() {
    assert_eq!(lines(SPAWN), [5]);
    assert_eq!(lines(TOKIO_SPAWN), [3]);
}

#[test]
fn ignores_fixed_literals_and_small_ranges() {
    assert!(lines(FIXED).is_empty());
    let large = "async fn run() { join_all([a, b, c, d, e]).await; }\n";
    assert_eq!(lines(large), [1]);
}

#[test]
fn ignores_semaphores_and_bounded_stream_adapters() {
    assert!(lines(SEMAPHORE).is_empty());
    assert!(lines(BOUNDED_STREAMS).is_empty());
}

#[test]
fn ignores_rayon_and_test_scopes() {
    assert!(lines(RAYON).is_empty());
    assert!(lines(TEST_SCOPES).is_empty());
    assert!(run("tests/lib.rs", JOIN).is_empty());
}

#[test]
fn distinguishes_dynamic_ranges_and_while_iterators() {
    assert_eq!(lines(RANGES), [6, 9]);
}

#[test]
fn limiter_in_another_function_does_not_suppress_a_finding() {
    assert_eq!(lines(LIMITER_SCOPE), [5]);
}

#[test]
fn prefilter_skips_unrelated_rust() {
    assert!(lines("async fn run() { work().await; }\n").is_empty());
}

#[test]
fn ignores_unrelated_join_and_spawn_receivers() {
    assert!(lines(UNRELATED_CALLS).is_empty());
}
