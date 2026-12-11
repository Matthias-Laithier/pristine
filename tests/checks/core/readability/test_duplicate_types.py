from collections.abc import Mapping
from pathlib import Path

import pytest

from pristine.checks.core.readability.duplicate_types.check import CHECK, check_duplicate_types
from pristine.reports.findings import Finding, Severity
from tests.conftest import run_git

TS_USER_A = """// interface Fake { a: string; b: string; c: string }
export interface User {
  readonly id: string;
  email: string;
  role:
    | "admin"
    | "member"
  profile?: {
    avatar: string;
    bio: string;
  };
  format(): string;
}
"""
TS_USER_B = """export type User = {
  id: string
  email: string
  role: string
  profile?: Record<string, string>
}
"""
PY_ORDER_A = """from pydantic import BaseModel
from typing import ClassVar

class OrderSummary(BaseModel):
    SCHEMA_VERSION: ClassVar[int] = 1
    _cache: str = ""
    order_id: str
    customer_id: str
    total_cents: int
    currency: str
"""
PY_ORDER_B = """from dataclasses import dataclass

@dataclass
class OrderSummary:
    order_id: str
    customer_id: str
    total_cents: int
    currency: str
"""
PY_RENAMED_FIVE = """from typing import TypedDict

class {name}(TypedDict):
    id: str
    email: str
    name: str
    role: str
    created_at: str
"""
TS_RENAMED_FOUR = """export interface {name} {{
  id: string;
  email: string;
  name: string;
  role: string;
}}
"""


def _write_files(
    root: Path, files: Mapping[str, str], monkeypatch: pytest.MonkeyPatch, *, git: bool = False
) -> list[str]:
    for rel, content in files.items():
        target = root / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
    if git:
        run_git(root, "init")
        run_git(root, "add", ".")
    monkeypatch.chdir(root)
    return sorted(files)


def _summary(findings: list[Finding]) -> list[tuple[str, int, str, Severity, str]]:
    return [(f.path, f.line, f.check_id, f.severity, f.message) for f in findings]


def test_typescript_interface_and_type_duplicates(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    paths = _write_files(tmp_path, {"src/a.ts": TS_USER_A, "src/b.tsx": TS_USER_B}, monkeypatch)
    found = _summary(check_duplicate_types(paths))
    assert CHECK.check_id == "STR-23"
    assert len(found) == 1
    path, line, check_id, severity, message = found[0]
    assert (path, line, check_id, severity) == ("src/a.ts", 2, "STR-23", Severity.WARNING)
    assert "type User duplicates User at src/b.tsx:1" in message


def test_python_basemodel_dataclass_and_typeddict_duplicates(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {
        "billing/models.py": PY_ORDER_A,
        "checkout/models.py": PY_ORDER_B,
        "accounts/record.py": PY_RENAMED_FIVE.format(name="UserRecord"),
        "accounts/dto.py": PY_RENAMED_FIVE.format(name="UserDTO"),
    }
    paths = _write_files(tmp_path, files, monkeypatch)
    found = _summary(check_duplicate_types(paths))
    assert len(found) == 2
    assert (found[0][0], found[0][1]) == ("accounts/dto.py", 3)
    assert "UserRecord at accounts/record.py:3" in found[0][4]
    assert (found[1][0], found[1][1]) == ("billing/models.py", 4)
    assert "OrderSummary at checkout/models.py:4" in found[1][4]


def test_renamed_four_field_and_low_jaccard_are_exempt(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {
        "src/a.ts": TS_RENAMED_FOUR.format(name="AlphaModel"),
        "src/b.ts": TS_RENAMED_FOUR.format(name="BetaModel"),
        "src/c.ts": "export interface Account { id: string; email: string; plan: string; }\n",
        "src/d.ts": "export interface Account { id: string; balance: number; currency: string; }\n",
        "src/e.ts": "export interface Tiny { id: string; name: string; }\n",
        "src/f.ts": "export interface Tiny { id: string; name: string; }\n",
    }
    paths = _write_files(tmp_path, files, monkeypatch)
    assert check_duplicate_types(paths) == []


def test_generic_names_exempt_but_domain_payload_flagged(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    body = "  id: string;\n  label: string;\n  active: boolean;\n"
    exempt_names = ("ButtonProps", "AppState", "AuthContext", "ClientOptions", "ServerConfig", "Payload", "Response")
    files = {
        "src/a.ts": "".join(f"export interface {n} {{\n{body}}}\n" for n in (*exempt_names, "OrderPayload")),
        "src/b.ts": "".join(f"export interface {n} {{\n{body}}}\n" for n in (*exempt_names, "OrderPayload")),
    }
    paths = _write_files(tmp_path, files, monkeypatch)
    found = check_duplicate_types(paths)
    assert len(found) == 1
    assert "OrderPayload" in found[0].message


def test_exempt_paths_declaration_files_and_generated_headers(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {
        "src/user.ts": TS_USER_B,
        "src/user.d.ts": TS_USER_B,
        "src/user.test.ts": TS_USER_B,
        "tests/user.ts": TS_USER_B,
        "migrations/user.ts": TS_USER_B,
        "generated/user.ts": TS_USER_B,
        "stories/user.ts": TS_USER_B,
        "fixtures/user.ts": TS_USER_B,
        "examples/user.ts": TS_USER_B,
        "scripts/user.ts": TS_USER_B,
        "src/plain.js": TS_USER_B,
        "src/auto.ts": f"// @generated\n{TS_USER_B}",
    }
    paths = _write_files(tmp_path, files, monkeypatch)
    assert check_duplicate_types(paths) == []


def test_inheritance_manifest_roots_and_isolated_features_exempt(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "pristine.toml": 'isolated = ["features/*"]\n',
        "features/alpha/model.ts": TS_USER_B,
        "features/beta/model.ts": TS_USER_B,
        "src/ext_a.ts": "export interface Invoice extends BaseA {\n  id: string;\n  total: number;\n  paid: boolean;\n}\n",
        "src/ext_b.ts": "export interface Invoice extends BaseB {\n  id: string;\n  total: number;\n  paid: boolean;\n}\n",
        "svc_a/pyproject.toml": "[project]\nname = 'a'\n",
        "svc_a/order.py": PY_ORDER_A,
        "svc_b/pyproject.toml": "[project]\nname = 'b'\n",
        "svc_b/order.py": PY_ORDER_B,
    }
    paths = _write_files(tmp_path, files, monkeypatch)
    assert check_duplicate_types(paths) == []


def test_determinism_single_report_and_checked_scoping(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    files = {
        "src/a.ts": TS_USER_B,
        "src/b.ts": TS_USER_B,
        "src/c.ts": TS_USER_B,
        "src/other.ts": "export const VERSION = 1;\n",
    }
    _write_files(tmp_path, files, monkeypatch, git=True)
    all_found = check_duplicate_types(["src/c.ts", "src/a.ts", "src/b.ts"])
    assert len(all_found) == 1
    assert all_found[0].path == "src/a.ts"
    assert "User at src/b.ts:1, User at src/c.ts:1" in all_found[0].message
    scoped = check_duplicate_types(["src/b.ts"])
    assert len(scoped) == 1
    assert scoped[0].path == "src/b.ts"
    assert "User at src/a.ts:1, User at src/c.ts:1" in scoped[0].message
    assert check_duplicate_types(["src/other.ts"]) == []
