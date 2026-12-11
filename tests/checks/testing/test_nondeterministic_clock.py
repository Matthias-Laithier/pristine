from tests.conftest import RunPristine, rule_findings

CHECK_ID = "TEST-3"


def test_python_wall_clock_calls_flagged_unless_frozen_or_patched(run_pristine: RunPristine) -> None:
    unfrozen = (
        "import datetime as dt\n"
        "import time\n"
        "from datetime import date, datetime\n"
        "def test_clock() -> None:\n"
        "    assert datetime.now() and datetime.today() and date.today() and dt.datetime.now()\n"
        "    assert time.monotonic() >= 0 and time.perf_counter() >= 0\n"
    )
    frozen = (
        "from datetime import datetime\n"
        "from freezegun import freeze_time\n"
        "@freeze_time('2025-01-01')\n"
        "def test_ok() -> None:\n"
        "    assert datetime.now().year == 2025\n"
    )
    patched = (
        "from datetime import date\n"
        "from unittest.mock import patch\n"
        "def test_ok() -> None:\n"
        "    with patch('app.date'):\n"
        "        assert date.today()\n"
    )
    files = {"tests/test_clk.py": unfrozen, "tests/test_frz.py": frozen, "tests/test_pat.py": patched}
    _, report = run_pristine(files)
    assert rule_findings(report, CHECK_ID) == [(5, "warning")] * 4


def test_typescript_wall_clock_calls_flagged_unless_faked_or_explicit(run_pristine: RunPristine) -> None:
    source = (
        "import {describe, test, beforeEach, vi} from 'vitest';\n"
        "test('unfrozen', () => {\n"
        "  new Date();\n"
        "  Date.now();\n"
        "  new Date('2025-01-01');\n"
        "  new Date(1700000000000);\n"
        "});\n"
        "test('set', () => { vi.setSystemTime(new Date('2025-01-01')); new Date(); Date.now(); });\n"
        "test('spy', () => { vi.spyOn(Date, 'now').mockReturnValue(1); Date.now(); });\n"
        "describe('hook', () => {\n"
        "  beforeEach(() => vi.useFakeTimers());\n"
        "  test('ok', () => { new Date(); Date.now(); });\n"
        "});\n"
    )
    _, report = run_pristine({"tests/clk.test.ts": source})
    assert rule_findings(report, CHECK_ID) == [(3, "warning"), (4, "warning")]
