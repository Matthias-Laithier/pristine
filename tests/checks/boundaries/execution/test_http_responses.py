from tests.conftest import RunPristine, rule_findings


def test_flags_unchecked_fetch_responses_in_typescript(run_pristine: RunPristine) -> None:
    source = (
        "export async function loadBad(url: string): Promise<unknown> {\n"
        "  const res = await fetch(url);\n"
        "  return res.json();\n"
        "}\n"
        "export async function loadInline(url: string): Promise<unknown> {\n"
        "  return (await fetch(url)).text();\n"
        "}\n"
        "export async function loadGood(url: string): Promise<unknown> {\n"
        "  const res = await fetch(url);\n"
        "  if (!res.ok) {\n"
        "    throw new Error('request failed');\n"
        "  }\n"
        "  return res.json();\n"
        "}\n"
    )
    exit_code, report = run_pristine({"services/client.ts": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-17") == [(3, "error"), (6, "error")]


def test_flags_unchecked_python_http_responses(run_pristine: RunPristine) -> None:
    source = (
        "import httpx\n"
        "def bad_call(url: str) -> object:\n"
        "    response = httpx.get(url, timeout=5)\n"
        "    return response.json()\n"
        "def bad_inline(url: str) -> str:\n"
        "    return httpx.get(url, timeout=5).text\n"
        "def good_call(url: str) -> object:\n"
        "    response = httpx.get(url, timeout=5)\n"
        "    response.raise_for_status()\n"
        "    return response.json()\n"
    )
    exit_code, report = run_pristine({"services/client.py": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-17") == [(4, "error"), (6, "error")]


def test_flags_httpx_async_client_and_fetch_then_without_duplicates(run_pristine: RunPristine) -> None:
    py_source = (
        "import httpx\n"
        "async def load_user(url: str) -> object:\n"
        "    async with httpx.AsyncClient() as client:\n"
        "        resp = await client.get(url, timeout=5)\n"
        "        return resp.json()\n"
        "def outer(url: str) -> object:\n"
        "    def inner() -> object:\n"
        "        res = httpx.get(url, timeout=5)\n"
        "        return res.json()\n"
        "    return inner()\n"
    )
    ts_source = (
        "export function queryUser(url: string): Promise<unknown> {\n"
        "  return fetch(url).then((r) => r.json());\n"
        "}\n"
        "export function outer(url: string): () => Promise<unknown> {\n"
        "  return async () => {\n"
        "    const res = await fetch(url);\n"
        "    return res.json();\n"
        "  };\n"
        "}\n"
    )
    exit_code, report = run_pristine({"services/async_http.py": py_source, "services/query.ts": ts_source})
    assert exit_code == 1
    assert sorted(rule_findings(report, "SAFE-17")) == [(2, "error"), (5, "error"), (7, "error"), (9, "error")]


def test_flags_aiohttp_as_pattern_module_level_and_annotated_clients(run_pristine: RunPristine) -> None:
    source = (
        "import aiohttp\n"
        "import httpx\n"
        "shared = httpx.AsyncClient()\n"
        "async def fetch_aio(url: str) -> object:\n"
        "    async with aiohttp.ClientSession(timeout=aiohttp.ClientTimeout(total=5)) as session:\n"
        "        async with session.get(url) as resp:\n"
        "            return await resp.json()\n"
        "async def fetch_module(url: str) -> object:\n"
        "    r = await shared.get(url, timeout=5)\n"
        "    return r.json()\n"
        "async def fetch_param(client: httpx.AsyncClient, url: str) -> object:\n"
        "    r = await client.get(url, timeout=5)\n"
        "    return r.json()\n"
    )
    exit_code, report = run_pristine({"services/aio.py": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-17") == [(7, "error"), (10, "error"), (13, "error")]
