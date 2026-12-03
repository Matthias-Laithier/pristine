from tests.conftest import RunPristine, rule_findings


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
