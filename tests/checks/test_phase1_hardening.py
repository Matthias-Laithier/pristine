from pristine.cli.rendering import render_text
from pristine.reports.report import Report
from tests.conftest import RunPristine, rule_findings


def test_str4_guidance_forbids_blind_deletion_and_blocks_noqa_prose(run_pristine: RunPristine) -> None:
    source = (
        "def compute(x: int) -> int:\n"
        '    """Explain the invariant."""\n'
        "    # subtle rounding step\n"
        "    y = x + 1  # noqa: explain why we add one\n"
        "    return y  # noqa: F401\n"
    )
    _, report = run_pristine({"calc.py": source})
    findings = [f for f in report["findings"] if f["check_id"] == "STR-4"]
    assert [(f["line"], f["severity"]) for f in findings] == [(2, "error"), (3, "error"), (4, "error")]
    assert all("do NOT just delete it" in f["message"] for f in findings)


def test_ts_and_tsx_modern_constructs_parse_cleanly(run_pristine: RunPristine) -> None:
    files = {
        "types.ts": 'export type * from "./other";\nexport type * as NS from "./ns";\n',
        "app.test.tsx": (
            'import { vi, test, expect } from "vitest";\n'
            'vi.mock("react", async (importOriginal) => ({ ...(await importOriginal<typeof import("react")>()) }));\n'
            'test("renders", () => { expect(1 + 1).toBe(2); });\n'
        ),
        "nav.tsx": 'export function Nav() { return <a href="/admin?tab=runs&workflow=sync">Sync</a>; }\n',
    }
    _, report = run_pristine(files)
    assert report["unchecked"] == []
    assert report["verification_status"] == "complete"


def test_safe34_allows_async_server_component_fetch_and_never_suggests_use_effect(run_pristine: RunPristine) -> None:
    server_page = (
        "export default async function LoginPage() {\n"
        '  const res = await fetch("https://example.com/session");\n'
        "  if (!res.ok) return <div>error</div>;\n"
        "  return <div>{await res.text()}</div>;\n"
        "}\n"
    )
    bad_ref = (
        'import { useRef } from "react";\n'
        "export function Counter() {\n"
        "  const count = useRef(0);\n"
        "  count.current += 1;\n"
        "  return <div>{count.current}</div>;\n"
        "}\n"
    )
    _, report = run_pristine({"page.tsx": server_page, "counter.tsx": bad_ref})
    safe34 = [f for f in report["findings"] if f["check_id"] == "SAFE-34"]
    assert {f["path"] for f in safe34} == {"counter.tsx"}
    assert all("never useEffect" in f["message"] for f in safe34)


def test_safe41_rejects_json_parse_as_server_action_validation(run_pristine: RunPristine) -> None:
    source = (
        '"use server";\n'
        "export async function updateProfile(raw: string) {\n"
        "  const data = JSON.parse(raw);\n"
        "  await db.update(data);\n"
        "}\n"
    )
    _, report = run_pristine({"actions.ts": source})
    assert rule_findings(report, "SAFE-41") == [(2, "warning")]


def test_safe38_blocks_comment_or_param_startswith_bypass_and_flags_json_response_leak(
    run_pristine: RunPristine,
) -> None:
    py_source = (
        "from pathlib import Path\n"
        "from fastapi import FastAPI\n"
        "from fastapi.responses import JSONResponse\n"
        "app = FastAPI()\n"
        '@app.get("/dl/{name}")\n'
        "def dl(name: str):\n"
        '    if name.startswith("report"):\n'
        '        return Path("/srv/uploads") / name\n'
        "    try:\n"
        "        return 1\n"
        "    except Exception as exc:\n"
        '        return JSONResponse({"error": str(exc)}, status_code=500)\n'
    )
    _, report = run_pristine({"routes.py": py_source})
    assert rule_findings(report, "SAFE-38") == [(8, "error"), (12, "error")]


def test_safe6_tracks_local_sql_vars_blocks_uppercase_bypass_and_html_escape_in_sql(
    run_pristine: RunPristine,
) -> None:
    py_source = (
        "import html\n"
        "def find(cursor, user_id: str, USER_INPUT: str) -> None:\n"
        '    query = f"SELECT * FROM users WHERE id = {user_id}"\n'
        "    cursor.execute(query)\n"
        '    cursor.execute(f"SELECT * FROM users WHERE name = {USER_INPUT}")\n'
        '    cursor.execute(f"SELECT * FROM users WHERE bio = {html.escape(user_id)}")\n'
    )
    ts_source = (
        'import { exec } from "node:child_process";\n'
        "export function run(USER_ARG: string) {\n"
        "  const cmd = `git log ${USER_ARG}`;\n"
        "  exec(cmd);\n"
        "}\n"
    )
    _, report = run_pristine({"queries.py": py_source, "runner.ts": ts_source})
    safe6 = [(f["path"], f["line"]) for f in report["findings"] if f["check_id"] == "SAFE-6"]
    assert safe6 == [("queries.py", 4), ("queries.py", 5), ("queries.py", 6), ("runner.ts", 4)]


def test_dep6_catches_directory_cycle_through_index_facades(run_pristine: RunPristine) -> None:
    files = {
        "src/a/index.ts": 'export { aVal } from "./mod";\n',
        "src/a/mod.ts": 'import { bVal } from "../b";\nexport const aVal = bVal;\n',
        "src/b/index.ts": 'export { bVal } from "./mod";\n',
        "src/b/mod.ts": 'import { aVal } from "../a";\nexport const bVal = aVal;\n',
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 1
    assert len(rule_findings(report, "DEP-6")) == 1


def test_render_text_collapses_unsupported_files_and_keeps_parse_errors_individual() -> None:
    unsupported = {f"migrations/{i}.sql": "no grammar for this file type" for i in range(12)}
    unchecked = {**unsupported, "broken.py": "could not parse as python: syntax error"}
    report = Report([], unchecked, {}, 1, (), unsupported=unsupported)
    text = render_text(report, limit=None)
    assert "unchecked: broken.py (could not parse as python: syntax error)" in text
    assert "unsupported: 12 files, no grammar for this file type (.sql 12)" in text
    assert "migrations/0.sql" not in text
