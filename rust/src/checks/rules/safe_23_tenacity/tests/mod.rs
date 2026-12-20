use super::check_tenacity_bounds;
use crate::checks::boundaries::execution_b::test_support::{
    E, Python, W, assert_messages, case, line_severity, parse, run,
};

const POLICIES: &str = include_str!("fixtures/policies.py.txt");
const QUALITY: &str = include_str!("fixtures/quality.py.txt");
const EDGE: &str = include_str!("fixtures/edge.py.txt");

#[test]
fn flags_bare_retry_decorator() {
    let parsed = parse(
        "app/service.py",
        Python,
        "from tenacity import retry\n@retry\ndef fetch(): pass\n",
    );
    assert_eq!(check_tenacity_bounds(&parsed).len(), 1);
}

#[test]
fn safe23_policy_cases() {
    let findings = run(check_tenacity_bounds, "app/service.py", POLICIES, Python);
    assert_eq!(line_severity(&findings), [(2, E), (4, E), (6, E), (8, W), (10, W)]);
    assert_eq!(
        findings[0].message,
        "bare '@retry' has no 'stop=' or 'wait=' policy; pass an explicit stop= policy (such as stop_after_attempt(...) or stop_after_delay(...)) and pass an explicit wait= backoff policy (such as wait_exponential_jitter(...))"
    );
    assert_eq!(
        findings[3].message,
        "pass reraise=True so callers receive the real exception instead of RetryError"
    );
    assert_messages(
        &findings,
        &[
            (1, "has no 'wait=' backoff"),
            (2, "has no 'stop=' bound"),
            (4, "pass an explicit retry= predicate"),
        ],
    );
}

#[test]
fn safe23_quality_and_unbounded_cases() {
    let findings = run(check_tenacity_bounds, "app/service.py", QUALITY, Python);
    assert_eq!(
        line_severity(&findings),
        [(13, E), (13, W), (13, W), (16, E), (16, W), (19, E)]
    );
    assert_eq!(
        findings[0].message,
        "use AsyncRetrying inside async def instead of blocking Retrying"
    );
    assert_messages(
        &findings,
        &[(1, "add jitter"), (2, "retry="), (3, "Exception/BaseException")],
    );
    case! { check_tenacity_bounds, "app/service.py", Python, EDGE, [(2, E), (2, E), (2, E), (2, W)], [(0, "do not retry bare Exception"), (1, "uses 'stop=stop_never'"), (2, "uses 'wait=wait_none()'")] };
}

#[test]
fn honors_splat_test_and_async_retrying_exemptions() {
    let splat = "from tenacity import retry\n@retry(**kwargs)\ndef run() -> None:\n    pass\n";
    assert!(run(check_tenacity_bounds, "app/service.py", splat, Python).is_empty());
    let missing = "from tenacity.asyncio import AsyncRetrying\nasync def run() -> None:\n    async for attempt in AsyncRetrying():\n        with attempt:\n            return\n";
    case! { check_tenacity_bounds, "app/service.py", Python, missing, [(3, E), (3, E), (3, W), (3, W)], [] };
    assert!(run(check_tenacity_bounds, "tests/test_retry.py", missing, Python).is_empty());
}
