use crate::checks::boundaries::backend::test_support::{lines, py, py_at};
use crate::checks::rules::safe_29_cache_and_queues::caches::check_cache_and_queues as run;

const CACHE_DECORATORS: &str = r#"import functools
from functools import cache, lru_cache
@lru_cache(maxsize=16)
async def fetch_a(key: str) -> str:
    return key
@cache
async def fetch_b() -> str:
    return 'ok'
class Service:
    @lru_cache(maxsize=32)
    def lookup(self, key: str) -> str:
        return key
    @functools.cache
    def current(self) -> str:
        return 'x'
    @staticmethod
    @lru_cache(maxsize=32)
    def parse(raw: str) -> str:
        return raw
    @classmethod
    @lru_cache(maxsize=32)
    def build(cls, raw: str) -> str:
        return raw
"#;

const UNBOUNDED_CACHES: &str = r#"import functools
from functools import cache, lru_cache
@cache
def compute(x: int) -> int:
    return x * 2
@lru_cache(maxsize=None)
def parse(text: str) -> str:
    return text.strip()
@functools.lru_cache(None)
def variadic(*args: int) -> int:
    return sum(args)
@cache
def get_settings() -> dict[str, str]:
    return {'env': 'prod'}
@lru_cache(maxsize=None)
def get_config() -> dict[str, str]:
    return {'env': 'prod'}
@lru_cache
def default_bounded(x: int) -> int:
    return x
@lru_cache(maxsize=128)
def explicit_bounded(x: int) -> int:
    return x
"#;

const QUEUE_BOUNDS: &str = r#"import asyncio
import queue
from queue import LifoQueue, PriorityQueue
def build(limit: int, opts: dict[str, int]) -> list[object]:
    return [
        asyncio.Queue(),
        asyncio.Queue[int](),
        queue.Queue(0),
        LifoQueue(maxsize=0),
        PriorityQueue(maxsize=-1),
        asyncio.Queue(maxsize=64),
        asyncio.Queue(32),
        queue.Queue(limit),
        queue.Queue(**opts),
    ]
"#;

const QUEUE_COMMENTS: &str = r#"import queue
def queues() -> list[object]:
    return [
        queue.Queue(False),
        queue.Queue(
            # comment
        ),
        queue.Queue(
            # comment
            64,
        ),
        queue.Queue(0x0),
    ]
"#;

const ZERO_MAXSIZE_AND_REDIS: &str = r#"from functools import cache, lru_cache
class Service:
    @lru_cache(maxsize=0)
    def uncached_method(self, key: str) -> str:
        return key
    @classmethod
    @cache
    def singleton(cls) -> object:
        return cls()
@lru_cache(maxsize=(None))
def bad_parens(x: int) -> int:
    return x
"#;

const REDIS_KEYS: &str = "import redis\ndef f(cache, key):\n    return cache.keys(key)\n";

#[test]
fn safe_29_flags_async_and_instance_method_caches() {
    let findings = py(run, CACHE_DECORATORS);
    assert_eq!(lines(&findings), [3, 6, 10, 13]);
    assert!(findings[0].message.contains("coroutine"));
    assert!(findings[1].message.contains("coroutine"));
    assert!(findings[2].message.contains("pins self"));
    assert!(findings[3].message.contains("pins self"));
}
#[test]
fn safe_29_flags_only_unbounded_parameterized_caches() {
    let findings = py(run, UNBOUNDED_CACHES);
    assert_eq!(lines(&findings), [3, 6, 9]);
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("unbounded cache"))
    );
}
#[test]
fn safe_29_queue_bounds_comments_splats_and_tests() {
    let findings = py(run, QUEUE_BOUNDS);
    assert_eq!(lines(&findings), [6, 7, 8, 9, 10]);
    assert!(findings.iter().all(|finding| finding.message.contains("backpressure")));
    assert!(py_at(run, "tests/test_worker.py", QUEUE_BOUNDS).is_empty());
    assert_eq!(lines(&py(run, QUEUE_COMMENTS)), [4, 5, 12]);
    assert_eq!(lines(&py(run, ZERO_MAXSIZE_AND_REDIS)), [10]);
    let keys = py(run, REDIS_KEYS);
    assert_eq!(lines(&keys), [3]);
    assert!(keys[0].message.contains("scan_iter"));
}
