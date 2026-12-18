use super::check_boundary_parsing;
use crate::checks::boundaries::data_flow::common::test_support::{finding_lines, parse, parse_ts as parse_script};
use crate::syntax::ParsedFile;

fn lines(parsed: &ParsedFile) -> Vec<usize> {
    finding_lines(parsed, check_boundary_parsing)
}

#[test]
fn flags_typescript_assertions_and_typed_assignments_on_json() {
    let source = "interface User { id: string }\n\
                  export async function load(raw: string, res: Response): Promise<User> {\n\
                  \x20 const fromRaw = JSON.parse(raw) as User;\n\
                  \x20 const fromRes: User = await res.json();\n\
                  \x20 const safe: unknown = JSON.parse(raw);\n\
                  \x20 return fromRaw ?? fromRes ?? (safe as unknown);\n\
                  }\n";
    assert_eq!(lines(&parse_script("loader.ts", source)), vec![3, 4]);
}

#[test]
fn flags_fastapi_raw_dict_and_unvalidated_request_json() {
    let source = "from fastapi import APIRouter, Request\n\
                  router = APIRouter()\n\
                  @router.post('/items')\n\
                  async def create_item(payload: dict[str, object]) -> dict[str, object]:\n\
                  \x20   return payload\n\
                  @router.put('/items')\n\
                  async def update_item(request: Request) -> object:\n\
                  \x20   return await request.json()\n";
    assert_eq!(lines(&parse("routes.py", source)), vec![4, 8]);
}

#[test]
fn allows_fastapi_route_with_pydantic_validation() {
    let source = "from fastapi import APIRouter, FastAPI, Request\n\
                  from pydantic import BaseModel\n\
                  app = FastAPI()\n\
                  router = APIRouter()\n\
                  class Item(BaseModel):\n\
                  \x20   name: str\n\
                  @router.post('/items')\n\
                  async def create_item(payload: Item) -> Item:\n\
                  \x20   return payload\n\
                  @router.put('/items')\n\
                  async def update_item(request: Request) -> Item:\n\
                  \x20   raw = await request.json()\n\
                  \x20   return Item.model_validate(raw)\n\
                  app.include_router(router)\n";
    assert!(lines(&parse("routes.py", source)).is_empty());
}

#[test]
fn flags_python_hand_parsed_json_dict_digging() {
    let source = "import json\n\
                  def parse_user(text: str) -> tuple[object, object, object]:\n\
                  \x20   data = json.loads(text)\n\
                  \x20   return data.get('id'), data.get('name'), data['email']\n\
                  def dig_nested(text: str) -> object:\n\
                  \x20   payload = json.loads(text)\n\
                  \x20   return payload.get('user', {}).get('name')\n";
    assert_eq!(lines(&parse("parser.py", source)), vec![3, 7]);
}

#[test]
fn catches_wrapped_dict_routes_two_step_casts_and_zod_any() {
    let py_source = "from typing import Annotated\n\
                     from fastapi import APIRouter, Body, Depends\n\
                     router = APIRouter()\n\
                     @router.post('/wrapped')\n\
                     async def wrapped(\n\
                     \x20   body: dict[str, str] | None,\n\
                     \x20   extra: Annotated[dict[str, str], Body()],\n\
                     \x20   cfg: dict[str, str] = Depends(get_cfg),\n\
                     ) -> object:\n\
                     \x20   return body, extra, cfg\n";
    assert_eq!(lines(&parse("wrapped.py", py_source)), vec![6, 7]);
    let ts_source = "import { z } from 'zod';\n\
                     interface User { id: string }\n\
                     export const Loose = z.any();\n\
                     export async function twoStep(res: Response): Promise<User> {\n\
                     \x20 const raw = await res.json();\n\
                     \x20 const stored = window.localStorage.getItem('user') as User;\n\
                     \x20 return (raw as User) ?? stored;\n\
                     }\n";
    assert_eq!(lines(&parse_script("two_step.ts", ts_source)), vec![3, 6, 7]);
}

#[test]
fn flags_discarded_zod_parse_and_allows_assigned_parse() {
    let source = "import { z } from 'zod';\n\
                  const Account = z.object({ id: z.string() });\n\
                  export async function validate(raw: unknown, other: { parse: (v: unknown) => void }) {\n\
                  \x20 Account.parse(raw);\n\
                  \x20 await UserSchema.parseAsync(raw);\n\
                  \x20 z.object({ ok: z.boolean() }).strict().parse(raw);\n\
                  \x20 const kept = Account.parse(raw);\n\
                  \x20 JSON.parse('{}');\n\
                  \x20 other.parse(raw);\n\
                  \x20 return kept;\n\
                  }\n";
    assert_eq!(lines(&parse_script("zod_parse.ts", source)), vec![4, 5, 6]);
}

#[test]
fn flags_router_search_params_form_entries_and_history_state_casts() {
    let source = "interface Tab { name: string }\n\
                  export function readSources(url: URL, searchParams: URLSearchParams, fd: FormData) {\n\
                  \x20 const a = searchParams.get('tab') as Tab;\n\
                  \x20 const b = url.searchParams.get('tab') as Tab;\n\
                  \x20 const c = URLSearchParams.get('tab') as Tab;\n\
                  \x20 const d = Object.fromEntries(fd) as Tab;\n\
                  \x20 const e = useLoaderData() as Tab;\n\
                  \x20 const f = useRouteLoaderData('root') as Tab;\n\
                  \x20 const g = history.state as Tab;\n\
                  \x20 const rawState = window.history.state;\n\
                  \x20 const h = rawState as Tab;\n\
                  \x20 const safe = history.state as unknown;\n\
                  \x20 return [a, b, c, d, e, f, g, h, safe];\n\
                  }\n";
    assert_eq!(
        lines(&parse_script("router_sources.ts", source)),
        vec![3, 4, 5, 6, 7, 8, 9, 11]
    );
}

#[test]
fn python_boundary_parsing_handles_qualified_types_depends_alias_and_mock_patch() {
    let source = "import typing\n\
                  from unittest import mock\n\
                  from fastapi import APIRouter, Body, Depends as Dep\n\
                  router = APIRouter()\n\
                  @router.post('/x')\n\
                  async def route(\n\
                  \x20   a: (dict | None),\n\
                  \x20   b: typing.Optional[dict[str, str]],\n\
                  \x20   c: typing.Annotated[dict[str, str], Body()],\n\
                  \x20   d: dict[str, str] = Dep(get_cfg),\n\
                  \x20   e: typing.Annotated[dict[str, str], Dep(get_cfg)] = None,\n\
                  ) -> object:\n\
                  \x20   return a, b, c, d, e\n\
                  @mock.patch('mod.fn')\n\
                  def patched(payload: dict[str, str]) -> dict[str, str]:\n\
                  \x20   return payload\n";
    assert_eq!(lines(&parse("edge.py", source)), vec![7, 8, 9]);
}

#[test]
fn script_boundary_parsing_handles_aliases_chained_casts_and_response_json_args() {
    let source = "import { z as schema } from 'zod';\n\
                  interface User { id: string }\n\
                  export const Loose = schema . any();\n\
                  export async function check(raw: string, data: User) {\n\
                  \x20 const ok = <unknown>JSON . parse(raw);\n\
                  \x20 const bad = JSON . parse(raw) as unknown as User;\n\
                  \x20 const out = NextResponse.json(data);\n\
                  \x20 const out2 = Response.json(data, { status: 200 });\n\
                  \x20 const S = schema.object({ id: schema.string() });\n\
                  \x20 S.parse (raw);\n\
                  \x20 return { ok, bad, out, out2 };\n\
                  }\n";
    assert_eq!(lines(&parse_script("edge.ts", source)), vec![3, 6, 10]);
}
