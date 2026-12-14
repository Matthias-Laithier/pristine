from pristine.project.commands.shell import command_swallows_failure
from tests.conftest import RunPristine, rule_findings


def test_python_runtime_footguns_subprocess_finally_asyncio_and_alembic(run_pristine: RunPristine) -> None:
    source = (
        "import asyncio\nimport subprocess\n\n"
        "GLOBAL_LOCK = asyncio.Lock()\n\n"
        "def run_cmd() -> int:\n"
        '    subprocess.run(["echo", "hi"])\n'
        '    proc = subprocess.Popen(["cat"], stdout=subprocess.PIPE)\n'
        "    proc.wait()\n"
        "    try:\n        return 1\n"
        "    finally:\n        return 2\n\n"
        "def upgrade(op, sa) -> None:\n"
        '    op.add_column("users", sa.Column("role", sa.String(), nullable=False))\n'
    )
    _, report = run_pristine({"src/ops.py": source})
    hits = rule_findings(report, "SAFE-40")
    assert {(4, "error"), (7, "warning"), (9, "error"), (13, "error"), (16, "warning")} <= set(hits)


def test_redis_keys_pydantic_dynamic_default_and_fastapi_204_body(run_pristine: RunPristine) -> None:
    redis_src = 'import redis\nclient = redis.Redis()\nkeys = client.keys("user:*")\n'
    pydantic_src = (
        "from datetime import datetime\nfrom pydantic import BaseModel, Field\n\n"
        "class Item(BaseModel):\n    created_at: datetime = Field(default=datetime.now())\n"
    )
    fastapi_src = (
        "from fastapi import FastAPI\napp = FastAPI()\n"
        '@app.delete("/items/{id}", status_code=204)\n'
        "def delete_item(id: str):\n    return {'deleted': id}\n"
    )
    _, report = run_pristine({"src/r.py": redis_src, "src/p.py": pydantic_src, "src/f.py": fastapi_src})
    assert rule_findings(report, "SAFE-29") == [(3, "error")]
    assert rule_findings(report, "SAFE-33") == [(5, "error")]
    assert rule_findings(report, "SAFE-30") == [(5, "error")]


def test_python_security_jwt_tls_extractall_weak_hash_and_cookie(run_pristine: RunPristine) -> None:
    source = (
        "import hashlib\nimport httpx\nimport jwt\nimport tarfile\n\n"
        "def hash_password(pw: bytes) -> str:\n    return hashlib.md5(pw).hexdigest()\n\n"
        "def bad_calls(resp, raw: str, archive: tarfile.TarFile) -> None:\n"
        '    jwt.decode(raw, options={"verify_signature": False})\n'
        '    httpx.get("https://example.com", verify=False)\n'
        '    archive.extractall("/tmp/out")\n'
        '    resp.set_cookie("sid", "abc", httponly=False)\n'
    )
    _, report = run_pristine({"src/sec.py": source})
    assert rule_findings(report, "SAFE-38") == [
        (7, "error"),
        (10, "error"),
        (11, "error"),
        (12, "error"),
        (13, "warning"),
    ]


def test_script_security_tls_storage_postmessage_sql_and_jwt(run_pristine: RunPristine) -> None:
    source = (
        'import crypto from "crypto";\n'
        'process.env.NODE_TLS_REJECT_UNAUTHORIZED = "0";\n'
        "const opts = { rejectUnauthorized: false };\n"
        'localStorage.setItem("access_token", tok);\n'
        'window.addEventListener("message", (e) => { handle(e.data); });\n'
        'function hashPassword(p: string) { return crypto.createHash("md5").update(p).digest("hex"); }\n'
        'jwt.verify(tok, key, { algorithms: ["none"] });\n'
        "db.query(`SELECT * FROM users WHERE id = ${userId}`);\n"
    )
    _, report = run_pristine({"src/sec.ts": source})
    assert rule_findings(report, "SAFE-38") == [
        (2, "error"),
        (3, "error"),
        (4, "warning"),
        (5, "warning"),
        (6, "error"),
        (7, "error"),
    ]
    assert rule_findings(report, "SAFE-6") == [(8, "error")]


def test_react_keys_length_leak_a11y_silent_catch_and_nextjs_traps(run_pristine: RunPristine) -> None:
    source = (
        'import { redirect } from "next/navigation";\n'
        'import { useQuery } from "@tanstack/react-query";\n'
        "const secret = process.env.NEXT_PUBLIC_API_SECRET;\n"
        "export function Panel({ items }: { items: string[] }) {\n"
        '  const q = useQuery({ queryKey: ["x"], queryFn: load, cacheTime: 5000 });\n'
        "  try { redirect('/login'); } catch (e) { console.error(e); }\n"
        "  void save().catch(() => {});\n"
        "  void readOptional().catch(() => null);\n"
        "  void import('./lazy').catch(() => {});\n"
        "  return (\n"
        "    <form>\n"
        "      <button>Submit</button>\n"
        '      <button type="button"><a href="/go">Bad</a></button>\n'
        "      {items.length && <ul>{items.map((x, idx) => <li key={`item-${idx}`}>{x}</li>)}</ul>}\n"
        "      <span key={Math.random()}>{q.data}</span>\n"
        "    </form>\n"
        "  );\n"
        "}\n"
    )
    _, report = run_pristine({"src/panel.tsx": source})
    assert rule_findings(report, "SAFE-21") == [(14, "error"), (15, "error")]
    assert rule_findings(report, "SAFE-34") == [(14, "warning")]
    assert rule_findings(report, "SAFE-22") == [(12, "warning"), (13, "error")]
    assert rule_findings(report, "SAFE-39") == [(7, "warning")]
    assert rule_findings(report, "SAFE-41") == [(3, "error"), (6, "error")]
    assert any(f["line"] == 5 for f in report["findings"] if f["check_id"] == "SAFE-35")


def test_popen_wait_exempts_drained_pipe_and_shell_exit_propagates_failure(run_pristine: RunPristine) -> None:
    drained = (
        "import subprocess\n"
        "def ok() -> int:\n"
        '    proc = subprocess.Popen(["cat"], stdout=subprocess.PIPE)\n'
        "    _ = proc.stdout.read()\n"
        "    return proc.wait()\n"
    )
    _, report = run_pristine({"src/ok.py": drained})
    assert rule_findings(report, "SAFE-40") == []
    assert command_swallows_failure('for s in *.sh; do sh -n "$s" || exit; done') is False
    assert command_swallows_failure("ruff check . || exit 0") is True
