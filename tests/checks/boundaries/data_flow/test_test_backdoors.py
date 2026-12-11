from tests.conftest import RunPristine, rule_findings


def test_flags_python_test_runtime_backdoors(run_pristine: RunPristine) -> None:
    source = (
        "import os\n"
        "import sys\n"
        "def authenticate() -> bool:\n"
        "    if 'pytest' in sys.modules:\n"
        "        return True\n"
        "    if 'unittest' in sys.modules or '_pytest' in sys.modules:\n"
        "        return True\n"
        "    if os.getenv('PYTEST_CURRENT_TEST'):\n"
        "        return True\n"
        "    if os.environ.get('TEST_MODE') or os.environ['TESTING']:\n"
        "        return True\n"
        "    if os.getenv('APP_ENV') == 'test':\n"
        "        return True\n"
        "    if os.environ.get('ENVIRONMENT', '').lower() == 'testing':\n"
        "        return True\n"
        "    return False\n"
    )
    exit_code, report = run_pristine({"auth.py": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-37") == [
        (4, "error"),
        (6, "error"),
        (8, "error"),
        (10, "error"),
        (12, "error"),
        (14, "error"),
    ]


def test_flags_script_test_runtime_backdoors(run_pristine: RunPristine) -> None:
    ts_source = (
        "export function shouldBypass(): boolean {\n"
        "  if (process.env.NODE_ENV === 'test') return true;\n"
        "  if (process.env.NODE_ENV !== 'test') console.info('prod');\n"
        "  if (import.meta.env.MODE === 'test') return true;\n"
        "  if (process.env.VITEST || process.env.JEST_WORKER_ID) return true;\n"
        "  if (process.env.TESTING || process.env.TEST_MODE) return true;\n"
        "  if (import.meta.env.VITEST || globalThis.__TEST__) return true;\n"
        "  return false;\n"
        "}\n"
    )
    exit_code, report = run_pristine({"bypass.ts": ts_source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-37") == [
        (2, "error"),
        (3, "error"),
        (4, "error"),
        (5, "error"),
        (6, "error"),
        (7, "error"),
    ]


def test_exempts_production_non_test_envs_and_test_files(run_pristine: RunPristine) -> None:
    prod_py = (
        "import os\n"
        "import sys\n"
        "def is_prod() -> bool:\n"
        "    if 'json' in sys.modules:\n"
        "        return os.getenv('APP_ENV') == 'production'\n"
        "    return False\n"
    )
    prod_ts = (
        "export function isProd(): boolean {\n"
        "  return process.env.NODE_ENV === 'production' && import.meta.env.MODE !== 'development';\n"
        "}\n"
    )
    test_py = "import sys\ndef helper() -> bool:\n    return 'pytest' in sys.modules\n"
    dts = "declare const flag: typeof globalThis.__TEST__;\n"
    exit_code, report = run_pristine(
        {
            "prod.py": prod_py,
            "prod.ts": prod_ts,
            "conftest.py": test_py,
            "tests/test_helper.py": test_py,
            "types.d.ts": dts,
        }
    )
    assert exit_code == 0
    assert rule_findings(report, "SAFE-37") == []
