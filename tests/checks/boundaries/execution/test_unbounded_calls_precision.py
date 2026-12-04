from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-3"


def test_axios_defaults_only_exempts_axios_and_fetch_ignores_comments(run_pristine: RunPristine) -> None:
    source = (
        'import axios from "axios";\n'
        "axios.defaults.timeout = 5000;\n"
        "await axios.get(url);\n"
        "await fetch(url);\n"
        "await fetch(url, /* options */ { method: 'POST' });\n"
        "await fetch(url, // trailing comment\n);\n"
    )
    _, report = run_pristine({"net.ts": source})
    assert rule_findings(report, CHECK_ID) == [(4, "warning"), (5, "warning"), (6, "warning")]


def test_python_redis_pool_url_timeout_positional_none_and_non_http_get(run_pristine: RunPristine) -> None:
    py_source = (
        "import socket\n"
        "from urllib.request import urlopen\n"
        "import redis\n"
        "import redis.asyncio\n"
        "redis.Redis(connection_pool=pool)\n"
        "redis.asyncio.Redis(connection_pool=pool)\n"
        "redis.from_url('redis://localhost:6379/0?socket_timeout=5')\n"
        "urlopen(url, None, None)\n"
        "socket.create_connection(addr, None)\n"
    )
    non_http = "def take(queue):\n    return queue.get(timeout=None)\n"
    _, report = run_pristine({"net.py": py_source, "queue_ops.py": non_http})
    assert rule_findings(report, CHECK_ID) == [(8, "error"), (9, "error")]
