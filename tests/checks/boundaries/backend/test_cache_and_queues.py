from pristine.checks.boundaries.backend.cache_and_queues import CHECK, CHECK_ID
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import parse_file


def _check(source: str, path: str = "app/worker.py") -> list[Finding]:
    return CHECK.run(parse_file(path, source, "python"))


def test_flags_cache_on_async_def_and_instance_methods_and_allows_static_and_class_methods() -> None:
    source = (
        "import functools\nfrom functools import cache, lru_cache\n"
        "@lru_cache(maxsize=16)\nasync def fetch_a(key: str) -> str:\n    return key\n"
        "@cache\nasync def fetch_b() -> str:\n    return 'ok'\n"
        "class Service:\n"
        "    @lru_cache(maxsize=32)\n    def lookup(self, key: str) -> str:\n        return key\n"
        "    @functools.cache\n    def current(self) -> str:\n        return 'x'\n"
        "    @staticmethod\n    @lru_cache(maxsize=32)\n    def parse(raw: str) -> str:\n        return raw\n"
        "    @classmethod\n    @lru_cache(maxsize=32)\n    def build(cls, raw: str) -> str:\n        return raw\n"
    )
    findings = _check(source)
    assert [(f.line, f.check_id, f.severity) for f in findings] == [
        (3, CHECK_ID, Severity.ERROR),
        (6, CHECK_ID, Severity.ERROR),
        (10, CHECK_ID, Severity.ERROR),
        (13, CHECK_ID, Severity.ERROR),
    ]
    assert "coroutine" in findings[0].message and "coroutine" in findings[1].message
    assert "pins self" in findings[2].message and "pins self" in findings[3].message


def test_flags_unbounded_cache_on_parameterized_functions_and_allows_zero_arg_and_bounded() -> None:
    source = (
        "import functools\nfrom functools import cache, lru_cache\n"
        "@cache\ndef compute(x: int) -> int:\n    return x * 2\n"
        "@lru_cache(maxsize=None)\ndef parse(text: str) -> str:\n    return text.strip()\n"
        "@functools.lru_cache(None)\ndef variadic(*args: int) -> int:\n    return sum(args)\n"
        "@cache\ndef get_settings() -> dict[str, str]:\n    return {'env': 'prod'}\n"
        "@lru_cache(maxsize=None)\ndef get_config() -> dict[str, str]:\n    return {'env': 'prod'}\n"
        "@lru_cache\ndef default_bounded(x: int) -> int:\n    return x\n"
        "@lru_cache(maxsize=128)\ndef explicit_bounded(x: int) -> int:\n    return x\n"
    )
    findings = _check(source)
    assert [(f.line, f.severity) for f in findings] == [(3, Severity.ERROR), (6, Severity.ERROR), (9, Severity.ERROR)]
    assert all("unbounded cache" in finding.message for finding in findings)


def test_flags_unbounded_queues_and_allows_positive_maxsize_and_tests() -> None:
    source = (
        "import asyncio\n"
        "import queue\n"
        "from queue import LifoQueue, PriorityQueue\n"
        "def build(limit: int, opts: dict[str, int]) -> list[object]:\n"
        "    return [\n"
        "        asyncio.Queue(),\n"
        "        asyncio.Queue[int](),\n"
        "        queue.Queue(0),\n"
        "        LifoQueue(maxsize=0),\n"
        "        PriorityQueue(maxsize=-1),\n"
        "        asyncio.Queue(maxsize=64),\n"
        "        asyncio.Queue(32),\n"
        "        queue.Queue(limit),\n"
        "        queue.Queue(**opts),\n"
        "    ]\n"
    )
    findings = _check(source)
    assert [(f.line, f.check_id, f.severity) for f in findings] == [
        (6, CHECK_ID, Severity.ERROR),
        (7, CHECK_ID, Severity.ERROR),
        (8, CHECK_ID, Severity.ERROR),
        (9, CHECK_ID, Severity.ERROR),
        (10, CHECK_ID, Severity.ERROR),
    ]
    assert all("backpressure" in finding.message for finding in findings)
    assert _check(source, "tests/test_worker.py") == []


def test_cache_zero_maxsize_parenthesized_none_and_classmethod_cls() -> None:
    source = (
        "from functools import cache, lru_cache\n"
        "class Service:\n"
        "    @lru_cache(maxsize=0)\n"
        "    def uncached_method(self, key: str) -> str:\n"
        "        return key\n"
        "    @classmethod\n"
        "    @cache\n"
        "    def singleton(cls) -> object:\n"
        "        return cls()\n"
        "@lru_cache(maxsize=(None))\n"
        "def bad_parens(x: int) -> int:\n"
        "    return x\n"
    )
    assert [(f.line, f.severity) for f in _check(source)] == [(10, Severity.ERROR)]


def test_queue_bool_false_and_comments_in_arguments() -> None:
    source = (
        "import queue\n"
        "def queues() -> list[object]:\n"
        "    return [\n"
        "        queue.Queue(False),\n"
        "        queue.Queue(\n"
        "            # comment\n"
        "        ),\n"
        "        queue.Queue(\n"
        "            # comment\n"
        "            64,\n"
        "        ),\n"
        "    ]\n"
    )
    assert [(f.line, f.severity) for f in _check(source)] == [(4, Severity.ERROR), (5, Severity.ERROR)]
