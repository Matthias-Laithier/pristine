from tests.conftest import RunPristine, rule_findings


def test_flags_tenacity_missing_stop_or_wait_and_allows_bounded_retries(run_pristine: RunPristine) -> None:
    source = (
        "from tenacity import retry, stop_after_attempt, wait_exponential_jitter\n"
        "@retry\n"
        "def bare_retry() -> int:\n"
        "    return 1\n"
        "@retry(stop=stop_after_attempt(3))\n"
        "def missing_wait() -> int:\n"
        "    return 2\n"
        "@retry(wait=wait_exponential_jitter())\n"
        "def missing_stop() -> int:\n"
        "    return 3\n"
        "@retry(stop=stop_after_attempt(3), wait=wait_exponential_jitter())\n"
        "def bounded() -> int:\n"
        "    return 4\n"
    )
    exit_code, report = run_pristine({"retries.py": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-23") == [(2, "error"), (5, "error"), (8, "error")]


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
    assert rule_findings(report, "SAFE-23") == [(3, "error"), (3, "error")]
