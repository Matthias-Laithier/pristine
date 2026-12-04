from tests.conftest import RunPristine, rule_findings

RETRY_QUALITY_SOURCE = """from tenacity import (
    AsyncRetrying,
    Retrying,
    retry,
    retry_if_exception_type,
    stop_after_attempt,
    wait_exponential,
    wait_fixed,
    wait_random,
)

async def bad_sync_retrying() -> None:
    for attempt in Retrying(stop=stop_after_attempt(3), wait=wait_fixed(1), reraise=True):
        with attempt:
            return

@retry(stop=stop_after_attempt(3), wait=wait_exponential(min=1, max=10), retry=retry_if_exception_type(Exception), reraise=True)
def broad_and_jitterless() -> int:
    return 1

@retry(stop=stop_after_attempt(3), wait=wait_exponential(min=1) + wait_random(0, 1), retry=retry_if_exception_type((TimeoutError, BaseException)), reraise=True)
def jittered_but_base_exception() -> int:
    return 2

async def good_async_retrying() -> None:
    async for attempt in AsyncRetrying(stop=stop_after_attempt(3), wait=wait_fixed(1) + wait_random(0, 1), retry=retry_if_exception_type(TimeoutError), reraise=True):
        with attempt:
            return
"""


def test_flags_tenacity_missing_stop_wait_or_reraise_and_allows_bounded_retries(run_pristine: RunPristine) -> None:
    source = (
        "from tenacity import retry, stop_after_attempt, wait_exponential_jitter\n"
        "@retry\n"
        "def bare_retry() -> int:\n"
        "    return 1\n"
        "@retry(stop=stop_after_attempt(3), reraise=True)\n"
        "def missing_wait() -> int:\n"
        "    return 2\n"
        "@retry(wait=wait_exponential_jitter(), reraise=True)\n"
        "def missing_stop() -> int:\n"
        "    return 3\n"
        "@retry(stop=stop_after_attempt(3), wait=wait_exponential_jitter())\n"
        "def missing_reraise() -> int:\n"
        "    return 4\n"
        "@retry(stop=stop_after_attempt(3), wait=wait_exponential_jitter(), reraise=True)\n"
        "def bounded() -> int:\n"
        "    return 5\n"
        "@retry(stop=stop_after_attempt(3), wait=wait_exponential_jitter(), retry_error_callback=lambda s: 0)\n"
        "def with_callback() -> int:\n"
        "    return 6\n"
    )
    exit_code, report = run_pristine({"retries.py": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-23") == [(2, "error"), (5, "error"), (8, "error"), (11, "warning")]


def test_flags_tenacity_asyncio_async_retrying_missing_bounds(run_pristine: RunPristine) -> None:
    source = (
        "from tenacity.asyncio import AsyncRetrying\n"
        "async def run() -> None:\n"
        "    async for attempt in AsyncRetrying():\n"
        "        with attempt:\n"
        "            return\n"
    )
    exit_code, report = run_pristine({"async_retry.py": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-23") == [(3, "error"), (3, "error"), (3, "warning")]


def test_flags_sync_retrying_in_async_broad_exception_and_jitterless_wait(run_pristine: RunPristine) -> None:
    exit_code, report = run_pristine({"retry_quality.py": RETRY_QUALITY_SOURCE})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-23") == [
        (13, "error"),
        (13, "warning"),
        (17, "error"),
        (17, "warning"),
        (21, "error"),
    ]
    messages = [finding["message"] for finding in report["findings"] if finding["check_id"] == "SAFE-23"]
    assert "AsyncRetrying" in messages[0]
    assert "jitter" in messages[1]
    assert "Exception/BaseException" in messages[2]


def test_flags_stop_never_wait_none_bare_retry_if_exception_type_and_none_callback(
    run_pristine: RunPristine,
) -> None:
    source = (
        "from tenacity import retry, retry_if_exception_type, stop_after_attempt, stop_never, wait_exponential_jitter, wait_none\n"
        "@retry(stop=stop_never, wait=wait_none(), retry=retry_if_exception_type(), retry_error_callback=None)\n"
        "def bad() -> int:\n"
        "    return 1\n"
        "@retry(stop=stop_after_attempt(3), wait=wait_exponential_jitter(), retry_error_callback=None, reraise=True)\n"
        "def ok() -> int:\n"
        "    return 2\n"
    )
    exit_code, report = run_pristine({"edge_retries.py": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-23") == [(2, "error"), (2, "error"), (2, "error"), (2, "warning")]
