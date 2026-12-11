from pristine.checks.testing.mock_discipline.check import CHECK
from pristine.reports.findings import Finding
from pristine.syntax.parsing import parse_file

PYTHON_UNSPECCED = """from unittest.mock import AsyncMock, MagicMock, Mock, patch
import unittest.mock as um


@patch("app.service.send")
def test_unspecced(mock_send) -> None:
    a = Mock()
    b = MagicMock(return_value=1)
    c = AsyncMock()
    d = um.Mock(spec=None)
    with patch("app.db.connect", return_value=None):
        with patch.object(Service, "fetch"):
            assert a and b and c and d and mock_send
"""

PYTHON_ALLOWED = """import os
from unittest.mock import AsyncMock, MagicMock, Mock, patch


class Service:
    def fetch(self) -> int:
        return 1


def fake_fetch() -> int:
    return 2


def test_specced() -> None:
    a = Mock(spec=Service)
    b = MagicMock(spec_set=Service)
    c = AsyncMock(wraps=fake_fetch)
    with patch("app.service.send", autospec=True):
        with patch("app.service.other", fake_fetch):
            with patch("os.scandir", wraps=os.scandir):
                with patch.object(Service, "fetch", fake_fetch):
                    with patch.dict(os.environ, {"A": "1"}):
                        assert a and b and c
"""

SCRIPT_MOCKS = """import { vi } from "vitest";

vi.mock("./auth");
vi.doMock("../db/client");
jest.mock("@/lib/api");
jest.unstable_mockModule("~/utils/format");
vi.mock("src/services/orders");
vi.mock("axios");
jest.mock("node:fs");
vi.mock("@aws-sdk/client-s3");
"""

SCRIPT_ASSET_MOCKS = """import { vi } from "vitest";

vi.mock("./globals.css", () => ({}));
vi.mock("./theme.module.scss", () => ({}));
jest.mock("../assets/logo.svg", () => "logo");
vi.mock("@/images/hero.png", () => "hero");
vi.mock("./fonts/inter.woff2", () => "");
vi.mock("./fixtures/users.json", () => ({ default: [] }));
vi.mock("./globals.css?raw", () => "");
"""


def _run(path: str, source: str, language: str) -> list[tuple[int, str]]:
    findings: list[Finding] = CHECK.run(parse_file(path, source, language))
    return [(f.line, f.severity.value) for f in findings]


def test_flags_unspecced_python_mocks_and_patches() -> None:
    assert _run("tests/test_mocks.py", PYTHON_UNSPECCED, "python") == [
        (5, "warning"),
        (7, "warning"),
        (8, "warning"),
        (9, "warning"),
        (10, "warning"),
        (11, "warning"),
        (12, "warning"),
    ]


def test_allows_specced_wrapped_and_concrete_python_mocks() -> None:
    assert _run("tests/test_good_mocks.py", PYTHON_ALLOWED, "python") == []
    assert _run("app/service.py", PYTHON_UNSPECCED, "python") == []


def test_flags_internal_script_module_mocks_and_allows_external_packages() -> None:
    assert _run("tests/orders.test.ts", SCRIPT_MOCKS, "typescript") == [
        (3, "warning"),
        (4, "warning"),
        (5, "warning"),
        (6, "warning"),
        (7, "warning"),
    ]
    assert _run("src/orders.ts", SCRIPT_MOCKS, "typescript") == []


def test_allows_static_asset_and_json_fixture_mocks() -> None:
    assert _run("tests/app.test.tsx", SCRIPT_ASSET_MOCKS, "tsx") == []
