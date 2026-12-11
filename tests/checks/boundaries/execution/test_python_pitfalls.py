from pristine.checks.boundaries.execution.python_pitfalls.check import CHECK, CHECK_ID
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import parse_file

ASYNC_INTERFACE_SOURCE = """from abc import ABC, abstractmethod
from typing import Protocol, overload, override
async def bad_sync(x: int) -> int:
    return x + 1
async def good_await(coro) -> object:
    return await coro
async def good_gen(items):
    for item in items:
        yield item
async def good_comp(aiter):
    return [x async for x in aiter]
class Repo(Protocol):
    async def fetch(self) -> int: ...
class Base(ABC):
    @abstractmethod
    async def run(self) -> None:
        raise NotImplementedError
class Sub(Base):
    async def handle(self) -> int: return 1
class Impl:
    @override
    async def run(self) -> None: return None
    @overload
    async def parse(self, v: int) -> int: ...
    async def __aenter__(self): return self
    async def sync_method(self) -> int: return 2
@app.exception_handler(ValueError)
async def handle_err(req, exc) -> str: return str(exc)
@app.middleware('http')
async def mw(req, call_next) -> object: return call_next
@workflow.defn
async def run_wf() -> int: return 1
@workflow.run
async def run_entry() -> int: return 2
@router.get('/items')
async def list_items() -> list[int]: return []
"""

MUTABLE_DEFAULTS_SOURCE = """from collections import defaultdict, deque
from collections.abc import AbstractSet, Collection, Iterable, Mapping, Sequence
from dataclasses import dataclass, field
from typing import ClassVar, Final
from pydantic import BaseModel
def bad_args(a: list[str] = [], b={}, c=set(), d=defaultdict(int), e=deque()) -> None:
    pass
def good_args(a: list[str] | None = None) -> None:
    pass
@dataclass
class BadDC:
    items: list[str] = []
    ok: list[str] = field(default_factory=list)
    shared: ClassVar[list[str]] = []
class Plain:
    cache: dict[str, int] = {}
    CONST_MAP: dict[str, int] = {}
    allowed: Final[list[str]] = []
    _fields_ = [('x', int)]
    __slots__ = ['a']
    ro_map: Mapping[str, int] = {'a': 1}
    ro_seq: Sequence[str] = ['a']
    ro_col: Collection[str] = ['a']
    ro_set: AbstractSet[str] = {'a'}
    ro_iter: Iterable[str] = ['a']
class Schema(BaseModel):
    tags: list[str] = []
"""

IMPORTS_SOURCE = """from typing import TYPE_CHECKING
import pytz
from jose import jwt
from passlib.context import CryptContext
import pkg_resources
from distutils.version import LooseVersion
from async_asgi_testclient import TestClient
def bad_inline() -> object:
    import json
    return json
def optional_dep() -> object:
    try:
        import uvloop
    except ImportError:
        return None
    return uvloop
def __getattr__(name: str) -> object:
    import os
    return getattr(os, name)
def type_only() -> None:
    if TYPE_CHECKING:
        import pathlib
"""


def _check(source: str, path: str = "app/service.py") -> list[Finding]:
    return CHECK.run(parse_file(path, source, "python"))


def test_cargo_cult_async_def_flags_sync_bodies_and_exempts_interfaces() -> None:
    findings = _check(ASYNC_INTERFACE_SOURCE)
    assert [(f.line, f.check_id, f.severity) for f in findings] == [
        (3, CHECK_ID, Severity.WARNING),
        (26, CHECK_ID, Severity.WARNING),
        (36, CHECK_ID, Severity.WARNING),
    ]
    assert _check(ASYNC_INTERFACE_SOURCE, "tests/test_service.py") == []


def test_asyncio_run_and_get_event_loop_rules() -> None:
    source = (
        "import asyncio\n"
        "async def nested() -> None:\n"
        "    await asyncio.sleep(0)\n"
        "    asyncio.run(work())\n"
        "def lib_entry() -> None:\n"
        "    asyncio.run(work())\n"
        "def legacy_loop() -> object:\n"
        "    return asyncio.get_event_loop()\n"
        "if __name__ == '__main__':\n"
        "    asyncio.run(work())\n"
    )
    findings = _check(source, "app/worker.py")
    assert [(f.line, f.severity) for f in findings] == [(4, Severity.ERROR), (6, Severity.WARNING), (8, Severity.ERROR)]
    for path in ("app/cli/run.py", "migrations/env.py", "alembic/env.py"):
        assert [(f.line, f.severity) for f in _check(source, path)] == [(4, Severity.ERROR), (8, Severity.ERROR)]
    assert [(f.line, f.severity) for f in _check(source, "tests/test_worker.py")] == [(4, Severity.ERROR)]


def test_mutable_defaults_and_class_attributes() -> None:
    findings = _check(MUTABLE_DEFAULTS_SOURCE)
    expected = [*[(6, Severity.ERROR)] * 5, (12, Severity.ERROR), (16, Severity.WARNING)]
    assert [(f.line, f.severity) for f in findings] == expected


def test_late_binding_closures_in_loops_and_comprehensions() -> None:
    source = (
        "def traps(items: list[int], rows: list[dict[str, int]]) -> list[object]:\n"
        "    fns = [lambda: x for x in items]\n"
        "    bound = [lambda x=x: x for x in items]\n"
        "    handlers = {}\n"
        "    for i in items:\n"
        "        fns.append(lambda: i)\n"
        "        handlers[i] = lambda: i\n"
        "        def inner() -> int:\n"
        "            return i\n"
        "        fns.append(inner)\n"
        "        ok = sorted(rows, key=lambda r: r[i])\n"
        "    return fns\n"
    )
    findings = _check(source)
    assert [(f.line, f.severity) for f in findings] == [
        (2, Severity.WARNING),
        (6, Severity.WARNING),
        (7, Severity.WARNING),
        (8, Severity.WARNING),
    ]


def test_inline_imports_and_legacy_packages() -> None:
    findings = _check(IMPORTS_SOURCE)
    assert [(f.line, f.severity) for f in findings] == [
        *[(line, Severity.ERROR) for line in range(2, 8)],
        (9, Severity.WARNING),
    ]
    assert len(_check(IMPORTS_SOURCE, "tests/test_legacy.py")) == 6


def test_exception_chaining_and_redundant_try_except() -> None:
    source = (
        "def bad_chain() -> None:\n"
        "    try:\n"
        "        work()\n"
        "    except ValueError as err:\n"
        "        raise RuntimeError('failed')\n"
        "def good_chains(primary_error: Exception) -> None:\n"
        "    try:\n"
        "        work()\n"
        "    except ValueError as err:\n"
        "        raise RuntimeError('failed') from err\n"
        "    try:\n"
        "        work()\n"
        "    except ValueError as err:\n"
        "        log(err)\n"
        "        raise err\n"
        "    try:\n"
        "        cleanup()\n"
        "    except RuntimeError:\n"
        "        raise primary_error\n"
        "def redundant() -> None:\n"
        "    try:\n"
        "        work()\n"
        "    except ValueError:\n"
        "        raise\n"
    )
    findings = _check(source)
    assert [(f.line, f.severity) for f in findings] == [(5, Severity.WARNING), (21, Severity.WARNING)]
