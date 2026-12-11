from tests.conftest import RunPristine, rule_findings

BAD_RESOURCES = """import subprocess
import tempfile
def bad_open(path: str) -> str:
    handle = open(path)
    return handle.read()
def bad_temp() -> str:
    tmp = tempfile.NamedTemporaryFile()
    return tmp.name
def bad_popen() -> object:
    proc = subprocess.Popen(['ls'])
    return proc.pid
def bad_lock(lock) -> None:
    lock.acquire()
    work()
    lock.release()
"""

GOOD_RESOURCES = """from contextlib import ExitStack
import subprocess
import tempfile
def good_all(path: str, lock, stack: ExitStack) -> object:
    with open(path) as handle:
        _ = handle.read()
    tmp = stack.enter_context(tempfile.NamedTemporaryFile())
    proc = subprocess.Popen(['ls'])
    try:
        lock.acquire()
        try:
            return tmp.name
        finally:
            lock.release()
    finally:
        proc.wait()
class Holder:
    def __init__(self, path: str) -> None:
        self.handle = open(path)
"""


def test_flags_disabled_tls_and_unmanaged_python_clients(run_pristine: RunPristine) -> None:
    source = (
        "import httpx\n"
        "def bad_client(url: str) -> object:\n"
        "    client = httpx.Client(verify=False)\n"
        "    response = client.get(url, timeout=5)\n"
        "    response.raise_for_status()\n"
        "    return response.json()\n"
        "def good_client(url: str) -> object:\n"
        "    with httpx.Client() as client:\n"
        "        response = client.get(url, timeout=5)\n"
        "        response.raise_for_status()\n"
        "        return response.json()\n"
    )
    exit_code, report = run_pristine({"services/http.py": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-19") == [(3, "error"), (3, "error")]


def test_flags_typescript_reject_unauthorized_false(run_pristine: RunPristine) -> None:
    source = "export const tlsOptions = { rejectUnauthorized: false };\n"
    exit_code, report = run_pristine({"services/tls.ts": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-19") == [(1, "error")]


def test_allows_non_http_ssl_flag_exit_stack_and_avoids_nested_duplicates(run_pristine: RunPristine) -> None:
    source = (
        "from contextlib import AsyncExitStack\n"
        "import httpx\n"
        "def make_db_config() -> object:\n"
        "    return DatabaseConfig(host='localhost', ssl=False)\n"
        "async def managed(stack: AsyncExitStack) -> object:\n"
        "    client = await stack.enter_async_context(httpx.AsyncClient())\n"
        "    return client\n"
        "def outer() -> object:\n"
        "    def inner() -> object:\n"
        "        client = httpx.Client()\n"
        "        return client.base_url\n"
        "    return inner()\n"
    )
    exit_code, report = run_pristine({"services/managed.py": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-19") == [(10, "error")]


def test_catches_leak_in_unrelated_with_and_parenthesized_ssl_and_ignores_non_http_get(
    run_pristine: RunPristine,
) -> None:
    http_source = (
        "import aiohttp\n"
        "import httpx\n"
        "def leak_inside_open() -> object:\n"
        "    with open('cfg.txt') as f:\n"
        "        client = httpx.Client()\n"
        "        return client.base_url\n"
        "def bad_ssl() -> object:\n"
        "    return aiohttp.TCPConnector(ssl=(False))\n"
    )
    non_http = "def fetch_task(tasks) -> object:\n    return tasks.get(verify=False)\n"
    exit_code, report = run_pristine({"services/http_cases.py": http_source, "services/tasks.py": non_http})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-19") == [(5, "error"), (8, "error")]


def test_exempts_as_pattern_and_client_factory_functions(run_pristine: RunPristine) -> None:
    source = (
        "import httpx\n"
        "async def managed_as() -> None:\n"
        "    client = httpx.AsyncClient()\n"
        "    async with client as c:\n"
        "        await c.get('https://example.com', timeout=5)\n"
        "def factory_return() -> httpx.Client:\n"
        "    client = httpx.Client()\n"
        "    return client\n"
        "async def factory_yield():\n"
        "    client = httpx.AsyncClient()\n"
        "    yield client\n"
        "async def factory_stack(stack) -> None:\n"
        "    client = httpx.AsyncClient()\n"
        "    await stack.enter_async_context(client)\n"
        "def factory_state(app) -> None:\n"
        "    client = httpx.AsyncClient()\n"
        "    app.state.client = client\n"
    )
    exit_code, report = run_pristine({"services/factories.py": source})
    assert exit_code == 0
    assert rule_findings(report, "SAFE-19") == []


def test_flags_unmanaged_python_resources_and_exempts_managed_patterns(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"services/bad_res.py": BAD_RESOURCES, "services/good_res.py": GOOD_RESOURCES})
    assert rule_findings(report, "SAFE-19") == [(4, "warning"), (7, "warning"), (10, "warning"), (13, "warning")]


def test_exempts_nonblocking_and_timed_acquire_in_conditional_tests(run_pristine: RunPristine) -> None:
    source = (
        "class Pool:\n"
        "    def try_work(self, lock) -> int:\n"
        "        if not self._capacity.acquire(blocking=False):\n"
        "            return 0\n"
        "        if lock.acquire(False):\n"
        "            pass\n"
        "        while lock.acquire(timeout=0.5):\n"
        "            break\n"
        "        taken = 1 if lock.acquire(blocking=False) else 0\n"
        "        return taken\n"
        "    def bad_acquire(self, lock) -> None:\n"
        "        if not lock.acquire():\n"
        "            return\n"
        "        lock.acquire(blocking=False)\n"
    )
    _, report = run_pristine({"services/pool.py": source})
    assert rule_findings(report, "SAFE-19") == [(12, "warning"), (14, "warning")]
