mod caches;
mod rust_caches;

#[cfg(test)]
mod tests;

use crate::checks::boundaries::backend::common::CACHES_CHECK_ID;
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;

pub const CHECK: FileCheck = FileCheck {
    check_id: CACHES_CHECK_ID,
    anchor: FindingScope::Line,
    title: "Cache Bounds and Queue Backpressure",
    summary: concat!(
        "Flags Python @functools.cache/@lru_cache on async def or instance methods, unbounded @cache or @lru_cache(maxsize=None) ",
        "on parameterized functions (zero-argument caches are allowed), and unbounded asyncio.Queue / queue.*Queue instances missing a positive maxsize=. ",
        "Rust unbounded channels (tokio, crossbeam, flume, futures, async_channel, kanal, loole, smol, async_std) and usize::MAX capacities, ",
        "unbounded #[cached], UnboundCache::new, LruCache::unbounded, and moka/mini_moka builders missing capacity/TTL, ",
        "stream buffered/buffer_unordered(usize::MAX), Axum to_bytes(..., usize::MAX) / DefaultBodyLimit::disable(), and Redis KEYS/.keys(wildcard) scans are included. ",
        "Python tests, Rust test scopes, and Cargo test targets are exempt."
    ),
    languages: CheckLanguages::PythonAndRust,
    run: caches::check_cache_and_queues,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/queues.rs",
    "fn make_bus() {\n    let _ = tokio::sync::mpsc::unbounded_channel::<u8>();\n}\n",
));
