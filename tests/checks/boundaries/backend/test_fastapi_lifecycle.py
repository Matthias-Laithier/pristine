from pristine.checks.boundaries.backend.fastapi_lifecycle.check import CHECK
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import parse_file


def _run(source: str, path: str = "app/routes.py") -> list[Finding]:
    return CHECK.run(parse_file(path, source, "python"))


def test_flags_request_scoped_dependencies_in_background_tasks() -> None:
    source = (
        "from typing import Annotated\n"
        "from fastapi import APIRouter, BackgroundTasks, Depends\n"
        "from sqlalchemy.ext.asyncio import AsyncSession\n"
        "router = APIRouter()\n"
        "@router.post('/orders')\n"
        "async def create_order(\n"
        "    bg: BackgroundTasks,\n"
        "    db: Annotated[AsyncSession, Depends(get_db)],\n"
        "    client: AsyncClient = Depends(get_client),\n"
        "    user_id: int = 1,\n"
        ") -> dict[str, int]:\n"
        "    bg.add_task(send_email, db)\n"
        "    bg.add_task(notify, http=client)\n"
        "    bg.add_task(audit, user_id)\n"
        "    return {'id': user_id}\n"
    )
    findings = _run(source)
    assert [(f.line, f.severity) for f in findings] == [
        (9, Severity.WARNING),
        (12, Severity.ERROR),
        (13, Severity.ERROR),
    ]
    assert "passes request-scoped dependency 'db' into BackgroundTasks" in findings[1].message
    assert "passes request-scoped dependency 'client' into BackgroundTasks" in findings[2].message


def test_flags_depends_default_with_scoped_type_and_ignores_non_route() -> None:
    source = (
        "from fastapi import FastAPI, BackgroundTasks, Depends\n"
        "app = FastAPI()\n"
        "@app.get('/sync')\n"
        "def run_sync(bg: BackgroundTasks, conn=Depends(AsyncConnection)) -> None:\n"
        "    bg.add_task(work, conn)\n"
        "def helper(bg: BackgroundTasks, db: Session) -> None:\n"
        "    bg.add_task(work, db)\n"
    )
    findings = _run(source)
    assert [(f.line, f.severity) for f in findings] == [(4, Severity.WARNING), (5, Severity.ERROR)]


def test_flags_deprecated_on_event_only_when_fastapi_imported() -> None:
    with_fastapi = (
        "from fastapi import FastAPI\n"
        "app = FastAPI()\n"
        "@app.on_event('startup')\n"
        "async def startup() -> None:\n"
        "    pass\n"
    )
    without_fastapi = "@bus.on_event('created')\ndef handle() -> None:\n    pass\n"
    findings = _run(with_fastapi)
    assert [(f.line, f.severity) for f in findings] == [(3, Severity.ERROR)]
    assert "deprecated '@on_event' hook" in findings[0].message
    assert _run(without_fastapi) == []


def test_flags_cors_wildcard_with_credentials_and_allows_safe_cors() -> None:
    source = (
        "from fastapi import FastAPI\n"
        "from fastapi.middleware.cors import CORSMiddleware\n"
        "app = FastAPI()\n"
        "app.add_middleware(CORSMiddleware, allow_origins=['*'], allow_credentials=True)\n"
        "app.add_middleware(CORSMiddleware, allow_origins=['https://app.example.com'], allow_credentials=True)\n"
        "app.add_middleware(CORSMiddleware, allow_origins=['*'], allow_credentials=False)\n"
    )
    findings = _run(source)
    assert [(f.line, f.severity) for f in findings] == [(4, Severity.ERROR)]


def test_flags_unclosed_lifespan_resources_and_allows_cleaned_ones() -> None:
    source = (
        "from contextlib import asynccontextmanager\n"
        "import asyncpg\n"
        "import httpx\n"
        "from fastapi import FastAPI\n"
        "from redis.asyncio import Redis\n"
        "from sqlalchemy.ext.asyncio import create_async_engine\n"
        "@asynccontextmanager\n"
        "async def lifespan(app: FastAPI):\n"
        "    app.state.http = httpx.AsyncClient()\n"
        "    app.state.engine = create_async_engine('postgresql+asyncpg://db')\n"
        "    app.state.pool = await asyncpg.create_pool('postgresql://db')\n"
        "    app.state.redis = Redis.from_url('redis://localhost')\n"
        "    yield\n"
        "    await app.state.engine.dispose()\n"
        "    await app.state.pool.close()\n"
    )
    findings = _run(source)
    assert [(f.line, f.severity) for f in findings] == [(9, Severity.ERROR), (12, Severity.ERROR)]


def test_allows_context_managed_and_exit_stack_lifespan_resources() -> None:
    source = (
        "from contextlib import AsyncExitStack, asynccontextmanager\n"
        "import httpx\n"
        "from fastapi import FastAPI\n"
        "from mistralai import Mistral\n"
        "@asynccontextmanager\n"
        "async def app_life(app: FastAPI):\n"
        "    stack = AsyncExitStack()\n"
        "    async with httpx.AsyncClient() as client:\n"
        "        app.state.http = client\n"
        "        app.state.ai = await stack.enter_async_context(Mistral(api_key='k'))\n"
        "        yield\n"
    )
    assert _run(source) == []


def test_flags_unbounded_upload_file_read_and_allows_guarded_or_chunked() -> None:
    source = (
        "from fastapi import FastAPI, UploadFile\n"
        "app = FastAPI()\n"
        "@app.post('/bad')\n"
        "async def bad_upload(file: UploadFile) -> int:\n"
        "    data = await file.read()\n"
        "    return len(data)\n"
        "@app.post('/chunked')\n"
        "async def chunked_upload(file: UploadFile) -> int:\n"
        "    chunk = await file.read(65536)\n"
        "    return len(chunk)\n"
        "@app.post('/guarded')\n"
        "async def guarded_upload(file: UploadFile) -> int:\n"
        "    if file.size and file.size > MAX_BYTES:\n"
        "        raise ValueError('too large')\n"
        "    data = await file.read()\n"
        "    return len(data)\n"
    )
    findings = _run(source)
    assert [(f.line, f.severity) for f in findings] == [(5, Severity.WARNING)]


def test_skips_test_paths_and_non_python() -> None:
    source = "from fastapi import FastAPI\napp = FastAPI()\n@app.on_event('startup')\ndef boot() -> None:\n    pass\n"
    assert _run(source, path="tests/test_app.py") == []
    assert CHECK.run(parse_file("app.ts", "const x = 1;\n", "typescript")) == []


def test_fastapi_lifecycle_upload_comments_minus_one_and_unawaited_aclose() -> None:
    source = (
        "from contextlib import asynccontextmanager\n"
        "import httpx\n"
        "from fastapi import FastAPI, UploadFile\n"
        "app = FastAPI()\n"
        "@app.post('/upload')\n"
        "async def upload(file: UploadFile) -> tuple[bytes, bytes]:\n"
        "    a = await file.read(\n"
        "        # unbounded\n"
        "    )\n"
        "    b = await file.read(-1)\n"
        "    return a, b\n"
        "@asynccontextmanager\n"
        "async def lifespan(app: FastAPI):\n"
        "    app.state.http = httpx.AsyncClient()\n"
        "    yield\n"
        "    app.state.http.aclose()\n"
    )
    assert [(f.line, f.severity) for f in _run(source)] == [
        (7, Severity.WARNING),
        (10, Severity.WARNING),
        (14, Severity.ERROR),
    ]


def test_fastapi_lifecycle_allows_pydantic_client_body_in_background_tasks() -> None:
    source = (
        "from fastapi import BackgroundTasks, FastAPI\n"
        "from pydantic import BaseModel\n"
        "app = FastAPI()\n"
        "class Client(BaseModel):\n"
        "    name: str\n"
        "@app.post('/clients')\n"
        "async def create_client(client: Client, bg: BackgroundTasks) -> dict[str, str]:\n"
        "    bg.add_task(notify, client)\n"
        "    return {'name': client.name}\n"
    )
    assert _run(source) == []
