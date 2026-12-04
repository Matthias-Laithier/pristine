from pristine.checks.boundaries.data_flow.boundary_parsing.python_types import contains_raw_dict
from pristine.clients.injection.matching import InjectedClient, called_injections
from pristine.clients.injection.python import python_injected_clients
from pristine.clients.injection.script import script_injected_clients
from pristine.clients.script_calls import ScriptScopes, bound_names, qualified_script_call, script_bindings
from pristine.syntax.parsing import parse_file

DEEP_DEPTH = 1500


def test_iterative_walkers_handle_deeply_nested_annotations_and_patterns() -> None:
    deep_py_union = " | ".join(["int"] * DEEP_DEPTH + ["dict"])
    py_parsed = parse_file("deep.py", f"def f(x: {deep_py_union}) -> None:\n    pass\n", "python")
    param = next(iter(py_parsed.nodes_of("typed_parameter")))
    assert contains_raw_dict(param.child_by_field_name("type"))

    deep_py_client = " | ".join(["int"] * DEEP_DEPTH + ["httpx.AsyncClient"])
    py_client_src = f"import httpx\nasync def f(c: {deep_py_client}) -> None:\n    await c.get('/x')\n"
    assert list(python_injected_clients(parse_file("deep_client.py", py_client_src, "python"))) == [
        ("httpx.AsyncClient", 2)
    ]

    deep_ts_union = " | ".join(["number"] * DEEP_DEPTH + ["RedisClientType"])
    ts_client_src = (
        f"import type {{ RedisClientType }} from 'redis';\n"
        f"export function f(c: {deep_ts_union}) {{ return c.get('k'); }}\n"
    )
    assert list(script_injected_clients(parse_file("deep_client.ts", ts_client_src, "typescript"))) == [
        ("redis/RedisClientType", 2)
    ]

    deep_pattern = "[" * DEEP_DEPTH + "x" + "]" * DEEP_DEPTH
    pattern_parsed = parse_file("deep_pattern.ts", f"const {deep_pattern} = src;\n", "typescript")
    declarator = next(iter(pattern_parsed.nodes_of("variable_declarator")))
    assert bound_names(declarator.child_by_field_name("name")) == {"x"}


def test_python_injected_clients_unwrap_optional_union_and_respect_nested_boundaries() -> None:
    source = (
        "import typing\n"
        "from typing import Optional, Union\n"
        "import httpx\n"
        "async def a(c: Optional[httpx.AsyncClient]) -> None:\n"
        "    await c.get('/a')\n"
        "async def b(c: Union[httpx.AsyncClient, None]) -> None:\n"
        "    await c.get('/b')\n"
        "async def c(client: typing.Optional[httpx.AsyncClient]) -> None:\n"
        "    await client.get('/c')\n"
        "async def d(client: typing.Union[httpx.AsyncClient, None]) -> None:\n"
        "    await client.get('/d')\n"
        "class Outer:\n"
        "    def __init__(self, c: httpx.AsyncClient) -> None:\n"
        "        def nested() -> None:\n"
        "            self.c = c\n"
        "        class Inner:\n"
        "            def run(self) -> None:\n"
        "                self.c.get('/inner')\n"
    )
    parsed = parse_file("injected.py", source, "python")
    assert list(python_injected_clients(parsed)) == [
        ("httpx.AsyncClient", 4),
        ("httpx.AsyncClient", 6),
        ("httpx.AsyncClient", 8),
        ("httpx.AsyncClient", 10),
    ]


def test_script_injected_clients_handle_generics_and_stop_at_nested_classes() -> None:
    source = (
        "import type { RedisClientType } from 'redis';\n"
        "export function run(client: RedisClientType<Modules>) {\n"
        "  return client.get('k');\n"
        "}\n"
        "export class Outer {\n"
        "  private client!: RedisClientType<Modules>;\n"
        "  makeInner() {\n"
        "    return class Inner {\n"
        "      run() { return this.client.get('k'); }\n"
        "    };\n"
        "  }\n"
        "}\n"
    )
    parsed = parse_file("redis.ts", source, "typescript")
    assert list(script_injected_clients(parsed)) == [("redis/RedisClientType", 2)]


def test_called_injections_caches_callee_paths_per_scope() -> None:
    parsed = parse_file("scope.py", "def f(a, b):\n    a.get()\n    b.post()\n", "python")
    fn = next(iter(parsed.nodes_of("function_definition")))
    injections = [
        InjectedClient(fn, ("a",), "httpx.Client", 1),
        InjectedClient(fn, ("b",), "httpx.Client", 1),
    ]
    calls: list[object] = []

    def fake_paths(scope: object) -> set[tuple[str, ...]]:
        calls.append(scope)
        return {("a", "get"), ("b", "post")}

    assert list(called_injections(injections, fake_paths)) == [("httpx.Client", 1), ("httpx.Client", 1)]
    assert len(calls) == 1


def test_script_calls_handles_ts_class_shadowing_and_caches_script_bindings() -> None:
    source = (
        "import fs from 'node:fs';\n"
        "export function demo() {\n"
        "  class fs {\n"
        "    static readFileSync(p: string) { return p; }\n"
        "  }\n"
        "  return fs.readFileSync('x');\n"
        "}\n"
    )
    parsed = parse_file("shadow.ts", source, "typescript")
    first_bindings = script_bindings(parsed)
    assert script_bindings(parsed) is first_bindings
    scopes = ScriptScopes()
    call = next(iter(parsed.nodes_of("call_expression")))
    assert qualified_script_call(call, first_bindings, scopes) is None
