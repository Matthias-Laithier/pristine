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
