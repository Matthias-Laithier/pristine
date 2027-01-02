from pathlib import Path

import pytest

from tests.cli.rust_paths.harness import run_rust_check

BARE_UNPACKING = """import asyncio


async def decode(data, validate):
    try:
        return data, *(await asyncio.to_thread(validate, data))
    except Exception:
        pass
"""


def test_bare_unpacking_is_checked_at_its_original_position(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    (tmp_path / "decode.py").write_text(BARE_UNPACKING, encoding="utf-8")
    code, report = run_rust_check(tmp_path, monkeypatch)
    assert code == 1
    assert report["verification_status"] == "complete"
    swallowed = [finding for finding in report["findings"] if finding["check_id"] == "SAFE-4"]
    assert [(finding["path"], finding["line"]) for finding in swallowed] == [("decode.py", 7)]
