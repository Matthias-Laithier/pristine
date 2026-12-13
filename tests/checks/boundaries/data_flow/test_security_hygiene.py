from tests.conftest import RunPristine, rule_findings


def test_flags_python_hardcoded_secret_fallbacks(run_pristine: RunPristine) -> None:
    py_source = (
        "import os\n"
        "from pydantic import SecretStr\n"
        "from pydantic_settings import BaseSettings\n"
        "KEY = os.getenv('JWT_SECRET', 'dev-secret')\n"
        "PWD = os.environ.get('DB_PASSWORD', 'changeme')\n"
        "ALT = os.getenv('API_KEY') or 'fallback'\n"
        "OK_EMPTY = os.getenv('API_KEY', '')\n"
        "OK_NONE = os.getenv('API_KEY', None)\n"
        "OK_PORT = os.getenv('PORT', '8000')\n"
        "class Settings(BaseSettings):\n"
        "    secret_key: SecretStr = SecretStr('dev')\n"
        "    jwt_secret: str = 'changeme'\n"
        "    log_level: str = 'INFO'\n"
    )
    exit_code, report = run_pristine({"config.py": py_source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-38") == [(4, "error"), (5, "error"), (6, "error"), (11, "error"), (12, "error")]


def test_flags_script_hardcoded_secret_fallbacks(run_pristine: RunPristine) -> None:
    ts_source = (
        "export const jwtSecret = process.env.JWT_SECRET || 'dev-secret';\n"
        "export const apiKey = process.env.API_KEY ?? 'fallback-key';\n"
        "export const okEmpty = process.env.API_KEY ?? '';\n"
        "export const okPort = process.env.PORT || '3000';\n"
    )
    exit_code, report = run_pristine({"config.ts": ts_source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-38") == [(1, "error"), (2, "error")]


def test_flags_python_raw_exception_and_traceback_exposure(run_pristine: RunPristine) -> None:
    py_source = (
        "import traceback\n"
        "from fastapi import HTTPException, status\n"
        "from fastapi.responses import JSONResponse\n"
        "def run_job() -> None:\n"
        "    try: raise ValueError('boom')\n"
        "    except ValueError as err: raise HTTPException(status_code=500, detail=str(err)) from err\n"
        "def bad_gw() -> None:\n"
        "    try: raise ValueError('up')\n"
        "    except ValueError as err: raise HTTPException(status_code=status.HTTP_502_BAD_GATEWAY, detail=str(err))\n"
        "def broad_4xx() -> None:\n"
        "    try: raise RuntimeError('db')\n"
        "    except Exception as err: raise HTTPException(status_code=400, detail=str(err)) from err\n"
        "def repr_4xx() -> None:\n"
        "    try: raise ValueError('bad')\n"
        "    except ValueError as err: raise HTTPException(status_code=400, detail=repr(err)) from err\n"
        "def domain_4xx() -> None:\n"
        "    try: raise ValueError('invalid email')\n"
        "    except ValueError as err: raise HTTPException(status_code=400, detail=str(err)) from err\n"
        "def debug_view() -> JSONResponse:\n"
        "    return JSONResponse({'trace': traceback.format_exc()}, status_code=500)\n"
        "def safe_view() -> None:\n"
        "    try: raise ValueError('boom')\n"
        "    except ValueError as err: raise HTTPException(status_code=500, detail='Internal error') from err\n"
    )
    exit_code, report = run_pristine({"errors.py": py_source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-38") == [(6, "error"), (9, "error"), (12, "error"), (15, "error"), (20, "error")]


def test_flags_script_raw_exception_and_stack_exposure(run_pristine: RunPristine) -> None:
    ts_source = (
        "export function handler(res: any, c: any): void {\n"
        "  try { doWork(); } catch (err) {\n"
        "    res.status(500).json({ error: err.message });\n"
        "    res.status(400).json({ error: err.message });\n"
        "    res.status(400).json({ stack: err.stack });\n"
        "    c.json({ detail: String(err) }, 500);\n"
        "    NextResponse.json({ detail: err.message }, { status: 502 });\n"
        "  }\n"
        "}\n"
    )
    exit_code, report = run_pristine({"errors.ts": ts_source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-38") == [(3, "error"), (5, "error"), (6, "error"), (7, "error")]


def test_flags_python_timing_comparison_and_randomness(run_pristine: RunPristine) -> None:
    py_source = (
        "import hmac, random, secrets\n"
        "def verify(api_key: str, expected_signature: str, token: object, previous_access_token: str) -> bool:\n"
        "    if api_key == 'hardcoded': return True\n"
        "    if expected_signature != 'other': return False\n"
        "    if token == None or len(api_key) == 32 or token.type == 'bearer': return False\n"
        "    if token.access_token != previous_access_token: return False\n"
        "    return hmac.compare_digest(api_key, expected_signature)\n"
        "def generate_csrf_token() -> str: return ''.join(random.choices('abcdef', k=16))\n"
        "def pick_color() -> str: return random.choice(['red', 'blue'])\n"
        "def safe_token() -> str: return secrets.token_urlsafe(32)\n"
    )
    exit_code, report = run_pristine({"crypto.py": py_source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-38") == [(3, "error"), (4, "error"), (8, "error")]


def test_flags_script_timing_comparison_and_randomness(run_pristine: RunPristine) -> None:
    ts_source = (
        "export function verify(webhookSecret: string, provided: string, token: any, options?: any): boolean {\n"
        "  if (webhookSecret === provided) return true;\n"
        "  if (webhookSecret === null || token === undefined || webhookSecret === '') return false;\n"
        "  if (token.type === 'bearer' || typeof webhookSecret === 'string') return false;\n"
        "  if (token.accessToken !== options?.staleAccessToken) return false;\n"
        "  return false;\n"
        "}\n"
        "export function createSessionId(): string { return Math.random().toString(36); }\n"
        "export function rollDice(): number { return Math.floor(Math.random() * 6); }\n"
    )
    exit_code, report = run_pristine({"crypto.ts": ts_source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-38") == [(2, "error"), (8, "error")]


def test_skips_timing_comparison_in_browser_client_files_but_keeps_server_routes(run_pristine: RunPristine) -> None:
    cmp_src = (
        "export function same(accessToken: string, expected: string): boolean { return accessToken !== expected; }\n"
    )
    srv_src = f"import crypto from 'node:crypto';\nexport const h = crypto;\n{cmp_src}"
    exit_code, report = run_pristine(
        {
            "apps/web/src/lib/auth/directSession.ts": cmp_src,
            "src/components/Login.tsx": cmp_src,
            "frontend/src/decisionStore.ts": cmp_src,
            "apps/web/src/app/api/auth/route.ts": cmp_src,
            "apps/web/src/lib/auth/serverAuth.ts": srv_src,
            "server/auth.ts": cmp_src,
        }
    )
    assert exit_code == 1
    flagged = sorted((item["path"], item["line"]) for item in report["findings"] if item["check_id"] == "SAFE-38")
    assert flagged == [
        ("apps/web/src/app/api/auth/route.ts", 1),
        ("apps/web/src/lib/auth/serverAuth.ts", 3),
        ("server/auth.ts", 1),
    ]


def test_flags_python_unvalidated_path_traversal(run_pristine: RunPristine) -> None:
    py_source = (
        "import os\n"
        "from pathlib import Path\n"
        "from fastapi import APIRouter\n"
        "router = APIRouter()\n"
        "BASE = Path('/srv/uploads')\n"
        "@router.get('/files/{name}')\n"
        "def read_unsafe(name: str) -> str: return (BASE / name).read_text()\n"
        "@router.get('/legacy/{name}')\n"
        "def read_legacy(name: str) -> str: return open(os.path.join('/srv/uploads', name)).read()\n"
        "@router.get('/safe/{name}')\n"
        "def read_safe(name: str) -> str:\n"
        "    target = (BASE / name).resolve()\n"
        "    if not target.is_relative_to(BASE.resolve()): raise ValueError('bad path')\n"
        "    return target.read_text()\n"
    )
    exit_code, report = run_pristine({"routes.py": py_source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-38") == [(7, "error"), (9, "error")]


def test_flags_script_unvalidated_path_traversal_and_exempts_tests(run_pristine: RunPristine) -> None:
    ts_source = (
        "import path from 'node:path';\n"
        "export function downloadUnsafe(req: any): string {\n"
        "  const { file } = req.params;\n"
        "  return path.join('/srv/uploads', file);\n"
        "}\n"
        "export function downloadSafe(req: any): string {\n"
        "  const target = path.resolve('/srv/uploads', req.params.file);\n"
        "  if (!target.startsWith('/srv/uploads/')) throw new Error('bad');\n"
        "  return target;\n"
        "}\n"
    )
    test_py = "import os\nKEY = os.getenv('JWT_SECRET', 'test-only')\n"
    exit_code, report = run_pristine(
        {"routes.ts": ts_source, "conftest.py": test_py, "tests/test_cfg.py": test_py, "types.d.ts": ts_source}
    )
    assert exit_code == 1
    assert rule_findings(report, "SAFE-38") == [(4, "error")]
