from tests.conftest import RunPristine, rule_findings


def test_flags_typescript_assertions_and_typed_assignments_on_json(run_pristine: RunPristine) -> None:
    source = (
        "interface User { id: string }\n"
        "export async function load(raw: string, res: Response): Promise<User> {\n"
        "  const fromRaw = JSON.parse(raw) as User;\n"
        "  const fromRes: User = await res.json();\n"
        "  const safe: unknown = JSON.parse(raw);\n"
        "  return fromRaw ?? fromRes ?? (safe as unknown);\n"
        "}\n"
    )
    exit_code, report = run_pristine({"loader.ts": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-16") == [(3, "error"), (4, "error")]


def test_flags_fastapi_raw_dict_and_unvalidated_request_json(run_pristine: RunPristine) -> None:
    source = (
        "from fastapi import APIRouter, Request\n"
        "router = APIRouter()\n"
        "@router.post('/items')\n"
        "async def create_item(payload: dict[str, object]) -> dict[str, object]:\n"
        "    return payload\n"
        "@router.put('/items')\n"
        "async def update_item(request: Request) -> object:\n"
        "    return await request.json()\n"
    )
    exit_code, report = run_pristine({"routes.py": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-16") == [(4, "error"), (8, "error")]


def test_allows_fastapi_route_with_pydantic_validation(run_pristine: RunPristine) -> None:
    source = (
        "from fastapi import APIRouter, FastAPI, Request\n"
        "from pydantic import BaseModel\n"
        "app = FastAPI()\n"
        "router = APIRouter()\n"
        "class Item(BaseModel):\n"
        "    name: str\n"
        "@router.post('/items')\n"
        "async def create_item(payload: Item) -> Item:\n"
        "    return payload\n"
        "@router.put('/items')\n"
        "async def update_item(request: Request) -> Item:\n"
        "    raw = await request.json()\n"
        "    return Item.model_validate(raw)\n"
        "app.include_router(router)\n"
    )
    exit_code, report = run_pristine({"routes.py": source})
    assert exit_code == 0
    assert rule_findings(report, "SAFE-16") == []


def test_flags_python_hand_parsed_json_dict_digging(run_pristine: RunPristine) -> None:
    source = (
        "import json\n"
        "def parse_user(text: str) -> tuple[object, object, object]:\n"
        "    data = json.loads(text)\n"
        "    return data.get('id'), data.get('name'), data['email']\n"
        "def dig_nested(text: str) -> object:\n"
        "    payload = json.loads(text)\n"
        "    return payload.get('user', {}).get('name')\n"
    )
    exit_code, report = run_pristine({"parser.py": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-16") == [(3, "error"), (7, "error")]


def test_catches_wrapped_dict_routes_two_step_casts_zod_any_and_exempts_depends(run_pristine: RunPristine) -> None:
    py_source = (
        "from typing import Annotated\n"
        "from fastapi import APIRouter, Body, Depends\n"
        "router = APIRouter()\n"
        "@router.post('/wrapped')\n"
        "async def wrapped(\n"
        "    body: dict[str, str] | None,\n"
        "    extra: Annotated[dict[str, str], Body()],\n"
        "    cfg: dict[str, str] = Depends(get_cfg),\n"
        ") -> object:\n"
        "    return body, extra, cfg\n"
    )
    ts_source = (
        "import { z } from 'zod';\n"
        "interface User { id: string }\n"
        "export const Loose = z.any();\n"
        "export async function twoStep(res: Response): Promise<User> {\n"
        "  const raw = await res.json();\n"
        "  const stored = window.localStorage.getItem('user') as User;\n"
        "  return (raw as User) ?? stored;\n"
        "}\n"
    )
    exit_code, report = run_pristine({"wrapped.py": py_source, "two_step.ts": ts_source}, "--only", "SAFE-16")
    assert exit_code == 1
    assert rule_findings(report, "SAFE-16") == [(3, "error"), (6, "error"), (7, "error"), (6, "error"), (7, "error")]


def test_flags_discarded_zod_parse_and_allows_assigned_or_non_zod_parse(run_pristine: RunPristine) -> None:
    source = (
        "import { z } from 'zod';\n"
        "const Account = z.object({ id: z.string() });\n"
        "export async function validate(raw: unknown, other: { parse: (v: unknown) => void }) {\n"
        "  Account.parse(raw);\n"
        "  await UserSchema.parseAsync(raw);\n"
        "  z.object({ ok: z.boolean() }).strict().parse(raw);\n"
        "  const kept = Account.parse(raw);\n"
        "  JSON.parse('{}');\n"
        "  other.parse(raw);\n"
        "  return kept;\n"
        "}\n"
    )
    exit_code, report = run_pristine({"zod_parse.ts": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-16") == [(4, "error"), (5, "error"), (6, "error")]


def test_flags_router_search_params_form_entries_and_history_state_casts(run_pristine: RunPristine) -> None:
    source = (
        "interface Tab { name: string }\n"
        "export function readSources(url: URL, searchParams: URLSearchParams, fd: FormData) {\n"
        "  const a = searchParams.get('tab') as Tab;\n"
        "  const b = url.searchParams.get('tab') as Tab;\n"
        "  const c = URLSearchParams.get('tab') as Tab;\n"
        "  const d = Object.fromEntries(fd) as Tab;\n"
        "  const e = useLoaderData() as Tab;\n"
        "  const f = useRouteLoaderData('root') as Tab;\n"
        "  const g = history.state as Tab;\n"
        "  const rawState = window.history.state;\n"
        "  const h = rawState as Tab;\n"
        "  const safe = history.state as unknown;\n"
        "  return [a, b, c, d, e, f, g, h, safe];\n"
        "}\n"
    )
    exit_code, report = run_pristine({"router_sources.ts": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-16") == [
        (3, "error"),
        (4, "error"),
        (5, "error"),
        (6, "error"),
        (7, "error"),
        (8, "error"),
        (9, "error"),
        (11, "error"),
    ]


def test_python_boundary_parsing_handles_qualified_types_depends_alias_and_mock_patch(
    run_pristine: RunPristine,
) -> None:
    py_source = (
        "import typing\n"
        "from unittest import mock\n"
        "from fastapi import APIRouter, Body, Depends as Dep\n"
        "router = APIRouter()\n"
        "@router.post('/x')\n"
        "async def route(\n"
        "    a: (dict | None),\n"
        "    b: typing.Optional[dict[str, str]],\n"
        "    c: typing.Annotated[dict[str, str], Body()],\n"
        "    d: dict[str, str] = Dep(get_cfg),\n"
        "    e: typing.Annotated[dict[str, str], Dep(get_cfg)] = None,\n"
        ") -> object:\n"
        "    return a, b, c, d, e\n"
        "@mock.patch('mod.fn')\n"
        "def patched(payload: dict[str, str]) -> dict[str, str]:\n"
        "    return payload\n"
    )
    exit_code, report = run_pristine({"edge.py": py_source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-16") == [(7, "error"), (8, "error"), (9, "error")]


def test_script_boundary_parsing_handles_aliases_chained_casts_and_response_json_with_args(
    run_pristine: RunPristine,
) -> None:
    ts_source = (
        "import { z as schema } from 'zod';\n"
        "interface User { id: string }\n"
        "export const Loose = schema . any();\n"
        "export async function check(raw: string, data: User) {\n"
        "  const ok = <unknown>JSON . parse(raw);\n"
        "  const bad = JSON . parse(raw) as unknown as User;\n"
        "  const out = NextResponse.json(data);\n"
        "  const out2 = Response.json(data, { status: 200 });\n"
        "  const S = schema.object({ id: schema.string() });\n"
        "  S.parse (raw);\n"
        "  return { ok, bad, out, out2 };\n"
        "}\n"
    )
    exit_code, report = run_pristine({"edge.ts": ts_source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-16") == [(3, "error"), (6, "error"), (10, "error")]
