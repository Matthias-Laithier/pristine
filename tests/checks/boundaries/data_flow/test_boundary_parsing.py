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
        "from fastapi import APIRouter, Request\n"
        "from pydantic import BaseModel\n"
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
    exit_code, report = run_pristine({"wrapped.py": py_source, "two_step.ts": ts_source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-16") == [(3, "error"), (6, "error"), (7, "error"), (6, "error"), (7, "error")]
