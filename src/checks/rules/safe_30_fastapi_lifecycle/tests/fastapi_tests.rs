use crate::checks::boundaries::backend::test_support::{Severity, lines, lines_and_severities, py};
use crate::checks::rules::safe_30_fastapi_lifecycle::lifecycle::check_fastapi_lifecycle as run;

const SCOPED_BACKGROUND: &str = r#"from typing import Annotated
from fastapi import APIRouter, BackgroundTasks, Depends
from sqlalchemy.ext.asyncio import AsyncSession
router = APIRouter()
@router.post('/orders')
async def create_order(
    bg: BackgroundTasks,
    db: Annotated[AsyncSession, Depends(get_db)],
    client: AsyncClient = Depends(get_client),
    user_id: int = 1,
) -> dict[str, int]:
    bg.add_task(send_email, db)
    bg.add_task(notify, http=client)
    bg.add_task(audit, user_id)
    return {'id': user_id}
"#;

const DEFAULT_SCOPED_BACKGROUND: &str = r#"from fastapi import FastAPI, BackgroundTasks, Depends
app = FastAPI()
@app.get('/sync')
def run_sync(bg: BackgroundTasks, conn=Depends(AsyncConnection)) -> None:
    bg.add_task(work, conn)
def helper(bg: BackgroundTasks, db: Session) -> None:
    bg.add_task(work, db)
"#;

const PYDANTIC_CLIENT: &str = r#"from fastapi import BackgroundTasks, FastAPI
from pydantic import BaseModel
app = FastAPI()
class Client(BaseModel):
    name: str
@app.post('/clients')
async def create_client(client: Client, bg: BackgroundTasks) -> dict[str, str]:
    bg.add_task(notify, client)
    return {'name': client.name}
"#;

const ON_EVENT: &str = r#"from fastapi import FastAPI
app = FastAPI()
@app.on_event('startup')
async def startup() -> None:
    pass
"#;

const OTHER_ON_EVENT: &str = "@bus.on_event('created')\ndef handle() -> None:\n    pass\n";

const CORS: &str = r#"from fastapi import FastAPI
from fastapi.middleware.cors import CORSMiddleware
app = FastAPI()
app.add_middleware(CORSMiddleware, allow_origins=['*'], allow_credentials=True)
app.add_middleware(CORSMiddleware, allow_origins=['https://app.example.com'], allow_credentials=True)
app.add_middleware(CORSMiddleware, allow_origins=['*'], allow_credentials=False)
"#;

const LIFESPAN_CLEANUP: &str = r#"from contextlib import asynccontextmanager
import asyncpg
import httpx
from fastapi import FastAPI
from redis.asyncio import Redis
from sqlalchemy.ext.asyncio import create_async_engine
@asynccontextmanager
async def lifespan(app: FastAPI):
    app.state.http = httpx.AsyncClient()
    app.state.engine = create_async_engine('postgresql+asyncpg://db')
    app.state.pool = await asyncpg.create_pool('<SECRET>://db')
    app.state.redis = Redis.from_url('redis://localhost')
    yield
    await app.state.engine.dispose()
    await app.state.pool.close()
"#;

const LIFESPAN_MANAGED: &str = r#"from contextlib import AsyncExitStack, asynccontextmanager
import httpx
from fastapi import FastAPI
from mistralai import Mistral
@asynccontextmanager
async def app_life(app: FastAPI):
    stack = AsyncExitStack()
    async with httpx.AsyncClient() as client:
        app.state.http = client
        app.state.ai = await stack.enter_async_context(Mistral(api_key='k'))
        yield
"#;

const UPLOAD_GUARDS: &str = r#"from contextlib import asynccontextmanager
import httpx
from fastapi import FastAPI, UploadFile
app = FastAPI()
@app.post('/upload')
async def upload(file: UploadFile) -> tuple[bytes, bytes]:
    a = await file.read(
        # unbounded
    )
    b = await file.read(-1)
    return a, b
@asynccontextmanager
async def lifespan(app: FastAPI):
    app.state.http = httpx.AsyncClient()
    yield
    app.state.http.aclose()
"#;

const CHUNKED_UPLOADS: &str = r#"from fastapi import FastAPI, UploadFile
app = FastAPI()
@app.post('/chunked')
async def chunked_upload(file: UploadFile) -> int:
    chunk = await file.read(65536)
    return len(chunk)
@app.post('/guarded')
async def guarded_upload(file: UploadFile) -> int:
    if file.size and file.size > MAX_BYTES:
        raise ValueError('too large')
    data = await file.read()
    return len(data)
"#;

#[test]
fn safe_30_flags_scoped_background_dependencies() {
    let findings = py(run, SCOPED_BACKGROUND);
    assert_eq!(
        lines_and_severities(&findings),
        [(9, Severity::Warning), (12, Severity::Error), (13, Severity::Error)]
    );
    assert!(findings[1].message.contains("dependency 'db'"));
    assert!(findings[2].message.contains("dependency 'client'"));
    let default_scoped = py(run, DEFAULT_SCOPED_BACKGROUND);
    assert_eq!(
        lines_and_severities(&default_scoped),
        [(4, Severity::Warning), (5, Severity::Error)]
    );
    assert!(py(run, PYDANTIC_CLIENT).is_empty());
}
#[test]
fn safe_30_flags_events_and_cors_only_for_fastapi() {
    let events = py(run, ON_EVENT);
    assert_eq!(lines(&events), [3]);
    assert!(events[0].message.contains("deprecated '@on_event'"));
    assert!(py(run, OTHER_ON_EVENT).is_empty());
    assert_eq!(lines(&py(run, CORS)), [4]);
}

#[test]
fn safe_30_lifespan_requires_cleanup_unless_context_managed() {
    assert_eq!(lines(&py(run, LIFESPAN_CLEANUP)), [9, 12]);
    assert!(py(run, LIFESPAN_MANAGED).is_empty());
}
#[test]
fn safe_30_upload_guards_chunking_comments_and_unawaited_cleanup() {
    assert_eq!(
        lines_and_severities(&py(run, UPLOAD_GUARDS)),
        [(7, Severity::Warning), (10, Severity::Warning), (14, Severity::Error),]
    );
    assert!(py(run, CHUNKED_UPLOADS).is_empty());
}
