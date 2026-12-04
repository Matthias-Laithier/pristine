from tests.conftest import RunPristine, rule_findings


def test_flags_python_manual_retry_loops_and_suggests_tenacity(run_pristine: RunPristine) -> None:
    source = (
        "import time\n"
        "def fetch_with_retry(action) -> object:\n"
        "    for attempt in range(3):\n"
        "        try:\n"
        "            return action()\n"
        "        except RuntimeError:\n"
        "            time.sleep(attempt + 1)\n"
        "    raise RuntimeError('failed')\n"
    )
    exit_code, report = run_pristine({"retry.py": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-18") == [(3, "error")]
    assert "tenacity" in report["findings"][0]["message"]


def test_flags_typescript_manual_retry_loops(run_pristine: RunPristine) -> None:
    source = (
        "export async function fetchWithRetry(action: () => Promise<string>): Promise<string> {\n"
        "  for (let attempt = 0; attempt < 3; attempt += 1) {\n"
        "    try {\n"
        "      return await action();\n"
        "    } catch {\n"
        "      await new Promise((resolve) => setTimeout(resolve, 100));\n"
        "    }\n"
        "  }\n"
        "  throw new Error('failed');\n"
        "}\n"
    )
    exit_code, report = run_pristine({"retry.ts": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-18") == [(2, "error")]


def test_allows_plain_sleep_loop_without_try_except(run_pristine: RunPristine) -> None:
    source = (
        "import time\n"
        "def poll_until_ready(check) -> bool:\n"
        "    for _ in range(3):\n"
        "        if check():\n"
        "            return True\n"
        "        time.sleep(1)\n"
        "    return False\n"
    )
    exit_code, report = run_pristine({"poll.py": source})
    assert exit_code == 0
    assert rule_findings(report, "SAFE-18") == []


def test_allows_daemon_worker_polling_loop_without_retry_sleep_in_except(run_pristine: RunPristine) -> None:
    source = (
        "import asyncio\n"
        "async def worker_loop(shutdown, process_job, log_error) -> None:\n"
        "    while not shutdown.is_set():\n"
        "        try:\n"
        "            await process_job()\n"
        "        except RuntimeError as error:\n"
        "            log_error(error)\n"
        "        await asyncio.sleep(5)\n"
    )
    exit_code, report = run_pristine({"worker.py": source})
    assert exit_code == 0
    assert rule_findings(report, "SAFE-18") == []


def test_catches_script_for_of_retries_and_ignores_nested_callbacks(run_pristine: RunPristine) -> None:
    ts_source = (
        "export async function retryForOf(delays: number[], action: () => Promise<string>): Promise<string> {\n"
        "  for (const ms of delays) {\n"
        "    try {\n"
        "      return await action();\n"
        "    } catch {\n"
        "      await new Promise((resolve) => setTimeout(resolve, ms));\n"
        "    }\n"
        "  }\n"
        "  throw new Error('failed');\n"
        "}\n"
        "export function notRetry(items: string[], onClick: (fn: () => void) => void): void {\n"
        "  for (const item of items) {\n"
        "    try {\n"
        "      onClick(() => { return; });\n"
        "    } catch {\n"
        "      onClick(() => { setTimeout(() => {}, 10); });\n"
        "    }\n"
        "  }\n"
        "}\n"
    )
    exit_code, report = run_pristine({"retry_of.ts": ts_source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-18") == [(2, "error")]


def test_python_retries_stop_at_nested_function_boundaries(run_pristine: RunPristine) -> None:
    py_source = (
        "import time\n"
        "def not_retry(items: list[str], register) -> None:\n"
        "    for item in items:\n"
        "        try:\n"
        "            def helper() -> int:\n"
        "                return 1\n"
        "            register(helper)\n"
        "        except RuntimeError:\n"
        "            def later() -> None:\n"
        "                time.sleep(1)\n"
        "            register(later)\n"
    )
    exit_code, report = run_pristine({"nested.py": py_source})
    assert exit_code == 0
    assert rule_findings(report, "SAFE-18") == []
