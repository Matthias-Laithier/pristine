use crate::checks::definitions::CheckLanguages;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

use super::*;

fn parse(path: &str, source: &str, language: Language) -> ParsedFile {
    ParsedFile::parse(
        path.to_string(),
        language,
        source.to_string(),
        crate::files::is_test_path(path),
    )
    .expect("source should parse")
}

fn run_at(check: fn(&ParsedFile) -> Vec<Finding>, path: &str, source: &str, language: Language) -> Vec<Finding> {
    check(&parse(path, source, language))
}

fn py(check: fn(&ParsedFile) -> Vec<Finding>, source: &str) -> Vec<Finding> {
    run_at(check, "app/api.py", source, Language::Python)
}

fn py_at(check: fn(&ParsedFile) -> Vec<Finding>, path: &str, source: &str) -> Vec<Finding> {
    run_at(check, path, source, Language::Python)
}

fn ts(check: fn(&ParsedFile) -> Vec<Finding>, source: &str) -> Vec<Finding> {
    run_at(check, "src/service.ts", source, Language::TypeScript)
}

fn lines(findings: &[Finding]) -> Vec<usize> {
    findings.iter().map(|finding| finding.line).collect()
}

fn lines_and_severities(findings: &[Finding]) -> Vec<(usize, Severity)> {
    findings
        .iter()
        .map(|finding| (finding.line, finding.severity))
        .collect()
}

#[test]
fn exports_all_backend_checks_in_id_order() {
    let ids: Vec<_> = FILE_CHECKS.iter().map(|check| check.check_id).collect();
    assert_eq!(ids, ["SAFE-28", "SAFE-29", "SAFE-30", "SAFE-31", "SAFE-32", "SAFE-33"]);
    assert_eq!(FILE_CHECKS[4].languages, CheckLanguages::All);
    assert!(
        FILE_CHECKS
            .iter()
            .enumerate()
            .all(|(index, check)| index == 4 || check.languages == CheckLanguages::PythonOnly)
    );
}

#[test]
fn safe_28_flags_loop_resources_and_stops_at_nested_scopes() {
    let source = r#"import httpx
from openai import OpenAI
from pydantic_settings import BaseSettings
class AppSettings(BaseSettings):
    key: str = 'x'
async def run(items: list[str]) -> None:
    for item in items:
        client = httpx.AsyncClient()
        def deferred() -> object:
            return httpx.AsyncClient()
        factory = lambda: httpx.AsyncClient()
    while items:
        ai = OpenAI()
        cfg = AppSettings()
        break
def lifespan() -> object:
    return httpx.Client()
"#;
    let findings = py(resource_lifecycle::check_resource_lifecycle, source);
    assert_eq!(lines(&findings), [8, 13, 14]);
    assert!(findings.iter().all(|finding| {
        finding.check_id == "SAFE-28"
            && finding.severity == Severity::Error
            && finding.message.contains("inside a loop")
    }));
}

#[test]
fn safe_28_flags_route_resources_with_qualified_aliases() {
    let source = r#"import boto3
import redis.asyncio as aioredis
from sqlalchemy import create_engine
from pydantic_settings import BaseSettings
class AppSettings(BaseSettings):
    dsn: str = 'db'
@app.get('/a')
async def get_a() -> object:
    return create_engine('<SECRET>://db')
@router.post('/b')
async def post_b() -> object:
    return aioredis.from_url('redis://cache')
@users_router.api_route('/c')
def route_c() -> tuple[object, object]:
    return boto3.client('s3'), AppSettings()
@router.get('/ok')
async def ok(client: object = Depends(get_client)) -> object:
    return client
"#;
    let findings = py(resource_lifecycle::check_resource_lifecycle, source);
    assert_eq!(lines(&findings), [9, 12, 15, 15]);
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("route handler") && finding.message.contains("Depends"))
    );
}

#[test]
fn safe_28_flags_only_uncached_settings_providers() {
    let source = r#"import functools
from functools import cache, lru_cache
from pydantic_settings import BaseSettings
class AppSettings(BaseSettings):
    env: str = 'dev'
def get_settings() -> AppSettings:
    return AppSettings()
def build_settings() -> AppSettings:
    cfg = AppSettings()
    return cfg
@lru_cache
def cached_a() -> AppSettings:
    return AppSettings()
@functools.lru_cache(maxsize=1)
def cached_b() -> AppSettings:
    return AppSettings()
@cache
def cached_c() -> AppSettings:
    return AppSettings()
@functools.cache
def cached_d() -> AppSettings:
    return AppSettings()
def bootstrap() -> str:
    settings = AppSettings()
    return settings.env
"#;
    let findings = py_at(resource_lifecycle::check_resource_lifecycle, "app/config.py", source);
    assert_eq!(lines(&findings), [6, 8]);
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("@lru_cache") && finding.message.contains(".env"))
    );
}

#[test]
fn safe_28_imported_provider_requires_depends_or_route_use() {
    let with_depends = r#"from fastapi import Depends
from app.config import AppSettings
def get_settings() -> AppSettings:
    return AppSettings()
@router.get('/health')
def health(s: AppSettings = Depends(get_settings)) -> str:
    return s.env
"#;
    assert_eq!(
        lines(&py(resource_lifecycle::check_resource_lifecycle, with_depends)),
        [3]
    );
    let with_route_call = r#"from .settings import AppSettings
def load_settings() -> AppSettings:
    return AppSettings()
@app.get('/info')
def info() -> str:
    return load_settings().env
"#;
    assert_eq!(
        lines(&py(resource_lifecycle::check_resource_lifecycle, with_route_call)),
        [2]
    );
    let standalone =
        "from app.config import AppSettings\ndef get_settings() -> AppSettings:\n    return AppSettings()\n";
    assert!(py(resource_lifecycle::check_resource_lifecycle, standalone).is_empty());
}

#[test]
fn safe_28_exemptions_and_zero_maxsize_match_python() {
    let source = "import httpx\n@app.get('/x')\ndef x() -> object:\n    return httpx.AsyncClient()\n";
    for path in ["tests/test_api.py", "scripts/smoke.py", "app/__main__.py"] {
        assert!(
            py_at(resource_lifecycle::check_resource_lifecycle, path, source).is_empty(),
            "{path}"
        );
    }
    let edge = r#"from functools import lru_cache
import httpx
from fastapi import Depends
from app.config import AppSettings
@lru_cache(maxsize=0)
def get_settings() -> AppSettings:
    return AppSettings()
@router.get('/health')
def health(s: AppSettings = Depends(dependency=get_settings), client=httpx.Client()) -> str:
    return s.env
"#;
    assert_eq!(lines(&py(resource_lifecycle::check_resource_lifecycle, edge)), [6]);
}

#[test]
fn safe_29_flags_async_and_instance_method_caches() {
    let source = r#"import functools
from functools import cache, lru_cache
@lru_cache(maxsize=16)
async def fetch_a(key: str) -> str:
    return key
@cache
async def fetch_b() -> str:
    return 'ok'
class Service:
    @lru_cache(maxsize=32)
    def lookup(self, key: str) -> str:
        return key
    @functools.cache
    def current(self) -> str:
        return 'x'
    @staticmethod
    @lru_cache(maxsize=32)
    def parse(raw: str) -> str:
        return raw
    @classmethod
    @lru_cache(maxsize=32)
    def build(cls, raw: str) -> str:
        return raw
"#;
    let findings = py(cache_and_queues::check_cache_and_queues, source);
    assert_eq!(lines(&findings), [3, 6, 10, 13]);
    assert!(findings[0].message.contains("coroutine"));
    assert!(findings[1].message.contains("coroutine"));
    assert!(findings[2].message.contains("pins self"));
    assert!(findings[3].message.contains("pins self"));
}

#[test]
fn safe_29_flags_only_unbounded_parameterized_caches() {
    let source = r#"import functools
from functools import cache, lru_cache
@cache
def compute(x: int) -> int:
    return x * 2
@lru_cache(maxsize=None)
def parse(text: str) -> str:
    return text.strip()
@functools.lru_cache(None)
def variadic(*args: int) -> int:
    return sum(args)
@cache
def get_settings() -> dict[str, str]:
    return {'env': 'prod'}
@lru_cache(maxsize=None)
def get_config() -> dict[str, str]:
    return {'env': 'prod'}
@lru_cache
def default_bounded(x: int) -> int:
    return x
@lru_cache(maxsize=128)
def explicit_bounded(x: int) -> int:
    return x
"#;
    let findings = py(cache_and_queues::check_cache_and_queues, source);
    assert_eq!(lines(&findings), [3, 6, 9]);
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("unbounded cache"))
    );
}

#[test]
fn safe_29_queue_bounds_comments_splats_and_tests() {
    let source = r#"import asyncio
import queue
from queue import LifoQueue, PriorityQueue
def build(limit: int, opts: dict[str, int]) -> list[object]:
    return [
        asyncio.Queue(),
        asyncio.Queue[int](),
        queue.Queue(0),
        LifoQueue(maxsize=0),
        PriorityQueue(maxsize=-1),
        asyncio.Queue(maxsize=64),
        asyncio.Queue(32),
        queue.Queue(limit),
        queue.Queue(**opts),
    ]
"#;
    let findings = py(cache_and_queues::check_cache_and_queues, source);
    assert_eq!(lines(&findings), [6, 7, 8, 9, 10]);
    assert!(findings.iter().all(|finding| finding.message.contains("backpressure")));
    assert!(py_at(cache_and_queues::check_cache_and_queues, "tests/test_worker.py", source,).is_empty());
    let comments = r#"import queue
def queues() -> list[object]:
    return [
        queue.Queue(False),
        queue.Queue(
            # comment
        ),
        queue.Queue(
            # comment
            64,
        ),
        queue.Queue(0x0),
    ]
"#;
    assert_eq!(
        lines(&py(cache_and_queues::check_cache_and_queues, comments)),
        [4, 5, 12]
    );
}

#[test]
fn safe_29_cache_zero_maxsize_and_redis_keys() {
    let source = r#"from functools import cache, lru_cache
class Service:
    @lru_cache(maxsize=0)
    def uncached_method(self, key: str) -> str:
        return key
    @classmethod
    @cache
    def singleton(cls) -> object:
        return cls()
@lru_cache(maxsize=(None))
def bad_parens(x: int) -> int:
    return x
"#;
    assert_eq!(lines(&py(cache_and_queues::check_cache_and_queues, source)), [10]);
    let redis = "import redis\ndef f(cache, key):\n    return cache.keys(key)\n";
    let findings = py(cache_and_queues::check_cache_and_queues, redis);
    assert_eq!(lines(&findings), [3]);
    assert!(findings[0].message.contains("scan_iter"));
}

#[test]
fn safe_30_flags_scoped_background_dependencies() {
    let source = r#"from typing import Annotated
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
    let findings = py(fastapi_lifecycle::check_fastapi_lifecycle, source);
    assert_eq!(
        lines_and_severities(&findings),
        [(9, Severity::Warning), (12, Severity::Error), (13, Severity::Error)]
    );
    assert!(findings[1].message.contains("dependency 'db'"));
    assert!(findings[2].message.contains("dependency 'client'"));

    let default_scoped = r#"from fastapi import FastAPI, BackgroundTasks, Depends
app = FastAPI()
@app.get('/sync')
def run_sync(bg: BackgroundTasks, conn=Depends(AsyncConnection)) -> None:
    bg.add_task(work, conn)
def helper(bg: BackgroundTasks, db: Session) -> None:
    bg.add_task(work, db)
"#;
    assert_eq!(
        lines_and_severities(&py(fastapi_lifecycle::check_fastapi_lifecycle, default_scoped)),
        [(4, Severity::Warning), (5, Severity::Error)]
    );

    let pydantic_client = r#"from fastapi import BackgroundTasks, FastAPI
from pydantic import BaseModel
app = FastAPI()
class Client(BaseModel):
    name: str
@app.post('/clients')
async def create_client(client: Client, bg: BackgroundTasks) -> dict[str, str]:
    bg.add_task(notify, client)
    return {'name': client.name}
"#;
    assert!(py(fastapi_lifecycle::check_fastapi_lifecycle, pydantic_client).is_empty());
}

#[test]
fn safe_30_flags_events_and_cors_only_for_fastapi() {
    let events = r#"from fastapi import FastAPI
app = FastAPI()
@app.on_event('startup')
async def startup() -> None:
    pass
"#;
    let findings = py(fastapi_lifecycle::check_fastapi_lifecycle, events);
    assert_eq!(lines(&findings), [3]);
    assert!(findings[0].message.contains("deprecated '@on_event'"));
    assert!(
        py(
            fastapi_lifecycle::check_fastapi_lifecycle,
            "@bus.on_event('created')\ndef handle() -> None:\n    pass\n",
        )
        .is_empty()
    );

    let cors = r#"from fastapi import FastAPI
from fastapi.middleware.cors import CORSMiddleware
app = FastAPI()
app.add_middleware(CORSMiddleware, allow_origins=['*'], allow_credentials=True)
app.add_middleware(CORSMiddleware, allow_origins=['https://app.example.com'], allow_credentials=True)
app.add_middleware(CORSMiddleware, allow_origins=['*'], allow_credentials=False)
"#;
    assert_eq!(lines(&py(fastapi_lifecycle::check_fastapi_lifecycle, cors)), [4]);
}

#[test]
fn safe_30_lifespan_requires_cleanup_unless_context_managed() {
    let source = r#"from contextlib import asynccontextmanager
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
    assert_eq!(lines(&py(fastapi_lifecycle::check_fastapi_lifecycle, source)), [9, 12]);
    let managed = r#"from contextlib import AsyncExitStack, asynccontextmanager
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
    assert!(py(fastapi_lifecycle::check_fastapi_lifecycle, managed).is_empty());
}

#[test]
fn safe_30_upload_guards_chunking_comments_and_unawaited_cleanup() {
    let source = r#"from contextlib import asynccontextmanager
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
    assert_eq!(
        lines_and_severities(&py(fastapi_lifecycle::check_fastapi_lifecycle, source)),
        [(7, Severity::Warning), (10, Severity::Warning), (14, Severity::Error),]
    );
    let guarded = r#"from fastapi import FastAPI, UploadFile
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
    assert!(py(fastapi_lifecycle::check_fastapi_lifecycle, guarded).is_empty());
}

#[test]
fn safe_30_http_exception_reraise_order_is_preserved() {
    let source = r#"from fastapi import APIRouter, HTTPException
router = APIRouter()
@router.get('/bad')
async def bad() -> dict[str, str]:
    try:
        raise HTTPException(status_code=404, detail='missing')
    except Exception:
        return {'error': 'oops'}
@router.get('/bare')
async def bare() -> dict[str, str]:
    try:
        raise HTTPException(status_code=400, detail='bad')
    except:
        return {'error': 'oops'}
@router.get('/good')
async def good() -> dict[str, str]:
    try:
        raise HTTPException(status_code=404, detail='missing')
    except HTTPException:
        raise
    except Exception:
        return {'error': 'oops'}
"#;
    let findings = py(fastapi_lifecycle::check_fastapi_lifecycle, source);
    assert_eq!(lines(&findings), [7, 13]);
    assert!(findings[0].message.contains("turns 4xx responses into 500s"));
}

#[test]
fn safe_30_legacy_defaults_include_non_route_depends_helpers() {
    let source = r#"from pathlib import Path as FsPath
from typing import Annotated
from fastapi import APIRouter, Body, Cookie, Depends, File, Form, Header, Path, Query
router = APIRouter()
def get_user(db=Depends(get_db), token: str = Header(...)) -> object:
    return db
@router.post('/items/{item_id}')
async def create_item(
    item_id: int = Path(...), q: str = Query(''), payload: dict[str, str] = Body(...),
    sid: str = Cookie(''), title: str = Form(''), raw: bytes = File(...),
    ok: Annotated[int, Query()] = 1, fs: FsPath = FsPath('.'),
) -> dict[str, int]:
    return {'id': item_id}
"#;
    assert_eq!(
        lines(&py(fastapi_lifecycle::check_fastapi_lifecycle, source)),
        [5, 5, 9, 9, 9, 10, 10, 10]
    );
}

#[test]
fn safe_30_orm_returns_require_unsafe_type_and_no_response_model() {
    let source = r#"from typing import Annotated, Any
from fastapi import APIRouter, Depends
from sqlalchemy import select
from sqlalchemy.ext.asyncio import AsyncSession
router = APIRouter()
class User(Base):
    pass
@router.get('/a/{uid}')
async def get_a(uid: int, session: Annotated[AsyncSession, Depends(get_db)]):
    return await session.get(User, uid)
@router.get('/b')
async def get_b(session: Annotated[AsyncSession, Depends(get_db)]) -> Any:
    res = await session.execute(select(User))
    return res.scalars().all()
@router.get('/c/{uid}')
async def get_c(uid: int, session: Annotated[AsyncSession, Depends(get_db)]) -> User:
    user = await session.scalar(select(User))
    return user
"#;
    let findings = py(fastapi_lifecycle::check_fastapi_lifecycle, source);
    assert_eq!(lines(&findings), [10, 14, 18]);
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("MissingGreenlet"))
    );

    let safe = r#"from typing import Annotated
from fastapi import APIRouter, Depends
from pydantic import BaseModel
from sqlalchemy.ext.asyncio import AsyncSession
router = APIRouter()
class User(Base):
    pass
class UserOut(BaseModel):
    id: int
@router.get('/safe_rm/{uid}', response_model=UserOut)
async def safe_rm(uid: int, session: Annotated[AsyncSession, Depends(get_db)]):
    return await session.get(User, uid)
@router.get('/safe_ret/{uid}')
async def safe_ret(uid: int, session: Annotated[AsyncSession, Depends(get_db)]) -> UserOut:
    return await session.get(User, uid)
"#;
    assert!(py(fastapi_lifecycle::check_fastapi_lifecycle, safe).is_empty());
}

#[test]
fn safe_30_no_content_routes_reject_body_returns() {
    let source = r#"from fastapi import APIRouter
router = APIRouter()
@router.get('/x', status_code=204)
def x():
    return {'x': 1}
@router.get('/y', status_code=204)
def y():
    return None
"#;
    assert_eq!(
        lines_and_severities(&py(fastapi_lifecycle::check_fastapi_lifecycle, source)),
        [(5, Severity::Error)]
    );
    assert!(
        py_at(
            fastapi_lifecycle::check_fastapi_lifecycle,
            "tests/test_routes.py",
            source,
        )
        .is_empty()
    );
}

#[test]
fn safe_31_sessionmakers_require_expire_on_commit_false() {
    let source = r#"from sqlalchemy.ext.asyncio import AsyncSession, async_sessionmaker
from sqlalchemy.orm import sessionmaker
bad_a = async_sessionmaker(engine)
bad_b = async_sessionmaker(engine, expire_on_commit=True)
bad_c = sessionmaker(bind=engine, class_=AsyncSession)
good_a = async_sessionmaker(engine, expire_on_commit=False)
good_b = sessionmaker(bind=engine, class_=AsyncSession, expire_on_commit=False)
good_sync = sessionmaker(bind=sync_engine)
good_kwargs = async_sessionmaker(engine, **opts)
"#;
    assert_eq!(
        lines_and_severities(&py(sqlalchemy_async::check_sqlalchemy_async, source)),
        [(3, Severity::Error), (4, Severity::Error), (5, Severity::Error),]
    );
}

#[test]
fn safe_31_engines_require_pre_ping_except_sqlite_and_special_pools() {
    let source = r#"from sqlalchemy import create_engine
from sqlalchemy.ext.asyncio import create_async_engine
bad_sync = create_engine('<SECRET>://localhost/app')
bad_async = create_async_engine(dsn, pool_pre_ping=False)
good_sync = create_engine('<SECRET>://localhost/app', pool_pre_ping=True)
good_async = create_async_engine(dsn, pool_pre_ping=True)
good_sqlite = create_engine('sqlite:///local.db')
good_async_sqlite = create_async_engine('sqlite+aiosqlite:///:memory:')
good_kwargs = create_async_engine(dsn, **engine_opts)
"#;
    assert_eq!(
        lines_and_severities(&py(sqlalchemy_async::check_sqlalchemy_async, source)),
        [(3, Severity::Warning), (4, Severity::Warning)]
    );
    let pools = r#"from sqlalchemy import create_engine
from sqlalchemy.pool import NullPool, StaticPool
eng_a = create_engine('<SECRET>://localhost/app', poolclass=NullPool)
eng_b = create_engine('<SECRET>://localhost/app', poolclass=StaticPool)
"#;
    assert!(py(sqlalchemy_async::check_sqlalchemy_async, pools).is_empty());
}

#[test]
fn safe_31_relationship_severity_depends_on_async_import() {
    let asynchronous = r#"from sqlalchemy.ext.asyncio import AsyncSession
from sqlalchemy.orm import relationship
class User:
    orders = relationship('Order')
    items = relationship('Item', lazy='select')
    tags = relationship('Tag', lazy=True)
    roles = relationship('Role', lazy='selectin')
    profile = relationship('Profile', lazy='joined')
    audit = relationship('Audit', lazy='raise')
    logs = relationship('Log', lazy='noload')
    dynamic = relationship('Dyn', **rel_kwargs)
"#;
    assert_eq!(
        lines_and_severities(&py(sqlalchemy_async::check_sqlalchemy_async, asynchronous)),
        [(4, Severity::Error), (5, Severity::Error), (6, Severity::Error),]
    );
    let synchronous = "from sqlalchemy.orm import relationship\nclass User:\n    orders = relationship('Order')\n    roles = relationship('Role', lazy='joined')\n";
    assert_eq!(
        lines_and_severities(&py(sqlalchemy_async::check_sqlalchemy_async, synchronous)),
        [(3, Severity::Warning)]
    );
}

#[test]
fn safe_31_aliases_write_only_mapped_and_tests() {
    let aliased = "import sqlalchemy.ext.asyncio as sa_async\nfactory = sa_async.async_sessionmaker(engine)\n";
    assert_eq!(
        lines_and_severities(&py(sqlalchemy_async::check_sqlalchemy_async, aliased)),
        [(2, Severity::Error)]
    );
    assert!(py_at(sqlalchemy_async::check_sqlalchemy_async, "tests/test_db.py", aliased,).is_empty());
    let write_only = r#"from sqlalchemy.ext.asyncio import AsyncSession
from sqlalchemy.orm import WriteOnlyMapped, relationship
class User:
    items: WriteOnlyMapped['Item'] = relationship()
"#;
    assert!(py(sqlalchemy_async::check_sqlalchemy_async, write_only).is_empty());
}

#[test]
fn safe_31_route_all_tracks_bounded_and_unbounded_variables() {
    let source = r#"from fastapi import APIRouter
from sqlalchemy import select
router = APIRouter()
@router.get('/users')
async def list_users(session):
    a = (await session.scalars(select(User))).all()
    b = session.query(User).filter(User.active).all()
    stmt = select(User)
    res = await session.execute(stmt)
    c = res.scalars().all()
    ok_a = (await session.scalars(select(User).limit(50))).all()
    bounded = select(User)
    bounded = bounded.limit(20)
    ok_b = (await session.scalars(bounded)).all()
    ok_c = session.query(User).first()
    return (a, b, c, ok_a, ok_b, ok_c)
def background_job(session):
    return session.query(User).all()
"#;
    let findings = py_at(sqlalchemy_async::check_sqlalchemy_async, "app/api/users.py", source);
    assert_eq!(lines(&findings), [6, 7, 10]);
    assert!(findings[0].message.contains("unbounded .all() query"));
}

#[test]
fn safe_31_repository_commits_depend_on_normalized_project_root() {
    let source = r#"class UserRepo:
    async def save(self, session, db, user) -> None:
        session.add(user)
        await session.commit()
        await db.commit()
        await session.flush()
"#;
    for path in [
        "app/repositories/users.py",
        "app/repos/users.py",
        "app/dal/users.py",
        "app/dao/users.py",
        "app/repository.py",
        "app/repo.py",
    ] {
        let findings = py_at(sqlalchemy_async::check_sqlalchemy_async, path, source);
        assert_eq!(lines(&findings), [4, 5], "{path}");
        assert!(findings[0].message.contains("flush()"));
    }
    assert!(
        py_at(
            sqlalchemy_async::check_sqlalchemy_async,
            "app/services/users.py",
            source,
        )
        .is_empty()
    );
    let commit = "async def login(session) -> None:\n    await session.commit()\n";
    for path in [
        "repos/myproject/src/services/auth.py",
        "/Users/alice/repos/myproject/src/services/auth.py",
        "/Users/alice/repos/myproject/services/auth.py",
    ] {
        assert!(
            py_at(sqlalchemy_async::check_sqlalchemy_async, path, commit).is_empty(),
            "{path}"
        );
    }
    assert_eq!(
        lines(&py_at(
            sqlalchemy_async::check_sqlalchemy_async,
            "repos/myproject/src/repositories/users.py",
            commit,
        )),
        [2]
    );
}

#[test]
fn safe_32_flags_sqlalchemy_select_and_session_get_in_loops() {
    let source = r#"from sqlalchemy import select
from sqlalchemy.ext.asyncio import AsyncSession
async def load_users(session: AsyncSession, user_ids: list[int]) -> list[object]:
    out = []
    for uid in user_ids:
        res = await session.execute(select(User).where(User.id == uid))
        one = await session.scalar(select(Profile).where(Profile.user_id == uid))
        many = await session.scalars(select(Order).where(Order.user_id == uid))
        got = await session.get(User, uid)
        out.append((res, one, many, got))
    return out
"#;
    let findings = py(loop_queries::check_loop_queries, source);
    assert_eq!(lines(&findings), [6, 7, 8, 9]);
    assert!(findings.iter().all(|finding| finding.severity == Severity::Error));
}

#[test]
fn safe_32_flags_database_fetches_and_redis_reads() {
    let source = r#"import asyncpg
from redis.asyncio import Redis
async def hydrate(conn: asyncpg.Connection, r: Redis, ids: list[str]) -> None:
    client = Redis.from_url('redis://localhost')
    for idx, user_id in enumerate(ids):
        await conn.fetch('SELECT * FROM orders WHERE user_id = $1', user_id)
        await conn.fetchrow('SELECT * FROM users WHERE id = $1', user_id)
        await conn.fetchval('SELECT count(*) FROM items WHERE id = $1', user_id)
        await r.get(f'user:{user_id}')
        await r.hget('profiles', user_id)
        await client.hgetall(user_id)
        await client.exists(user_id)
        await client.smembers(f'roles:{user_id}')
"#;
    assert_eq!(
        lines(&py(loop_queries::check_loop_queries, source)),
        [6, 7, 8, 9, 10, 11, 12, 13]
    );
}

#[test]
fn safe_32_exempts_batches_slices_async_loops_and_pipelines() {
    let source = r#"from itertools import batched
from more_itertools import chunked
from sqlalchemy import select
async def safe_loops(session: AsyncSession, conn: object, items: list[int], n: int) -> None:
    for i in range(n):
        await session.get(User, i)
    for group in batched(items, 50):
        await session.execute(select(User).where(User.id.in_(group)))
    for group in chunked(items, 50):
        await conn.fetch('SELECT * FROM u WHERE id = ANY($1)', group)
    for item in items[0:10]:
        await session.get(User, item)
    async for uid in stream:
        await session.get(User, uid)
    while items:
        await session.get(User, items.pop())
"#;
    assert!(py(loop_queries::check_loop_queries, source).is_empty());

    let pipelines = r#"from redis.asyncio import Redis
async def clean_ops(r: Redis, cache: dict[str, int], session: AsyncSession, keys: list[str]) -> None:
    async with r.pipeline() as pipe:
        for key in keys:
            pipe.get(key)
    for key in keys:
        async with r.pipeline() as pipe:
            pipe.hgetall(key)
        val = cache.get(key)
        await session.execute(select(User).where(User.active == True))
    for id in keys:
        await session.execute(select(User).where(User.id == other_id))
"#;
    assert!(py(loop_queries::check_loop_queries, pipelines).is_empty());
}

#[test]
fn safe_32_tracks_select_variables_and_comprehension_rebinding() {
    let source = r#"from sqlalchemy import select
from sqlalchemy.orm import Session
def load(engine, ids: list[int], ys: list[int]) -> None:
    with Session(engine) as session:
        for	uid in ids:
            stmt = select(User).where(User.id == uid)
            session.execute(stmt)
            session.get(User, uid)
            session.execute(select(User).where(User.id.in_([uid for uid in ys])))
"#;
    assert_eq!(
        lines_and_severities(&py(loop_queries::check_loop_queries, source)),
        [(7, Severity::Error), (8, Severity::Error)]
    );
    assert!(
        py(
            loop_queries::check_loop_queries,
            "def sync(repo, refs: list[str]) -> None:\n    for ref in refs:\n        repo.fetch(ref)\n",
        )
        .is_empty()
    );
}

#[test]
fn safe_32_skips_nested_functions_and_test_paths() {
    let nested = r#"from sqlalchemy import select
def outer(session: AsyncSession, ids: list[int]) -> list[object]:
    for uid in ids:
        def deferred(target: int) -> object:
            return session.execute(select(User).where(User.id == target))
    return []
"#;
    assert!(py(loop_queries::check_loop_queries, nested).is_empty());
    assert!(
        py_at(
            loop_queries::check_loop_queries,
            "tests/test_repo.py",
            "for uid in ids:\n    conn.fetch('SELECT 1', uid)\n",
        )
        .is_empty()
    );
}

#[test]
fn safe_32_flags_typescript_awaited_loop_queries() {
    let source = r#"async function hydrate(ids: string[]) {
  for (const id of ids) {
    await prisma.user.findUnique({ where: { id } });
    await db.select().from(users).where(eq(users.id, id));
    await pool.query('SELECT * FROM u WHERE id = $1', [id]);
    await redis.get(`user:${id}`);
    await fetch(`/api/users/${id}`);
  }
  for (let i = 0; i < ids.length; i++) {
    await prisma.user.findFirst({ where: { id: ids[i] } });
  }
  while (queue.length > 0) {
    const item = queue.pop();
    await prisma.item.count({ where: { id: item } });
  }
}
"#;
    assert_eq!(
        lines_and_severities(&ts(loop_queries::check_loop_queries, source)),
        [
            (3, Severity::Error),
            (4, Severity::Error),
            (5, Severity::Error),
            (6, Severity::Error),
            (7, Severity::Warning),
            (10, Severity::Error),
            (14, Severity::Error),
        ]
    );
}

#[test]
fn safe_32_flags_only_unbounded_prisma_find_many_in_routes() {
    let source = r#"export async function GET() {
  const all = await prisma.user.findMany();
  const filtered = await prisma.user.findMany({ where: { active: true } });
  const bounded = await prisma.user.findMany({ where: { active: true }, take: 50 });
  const spread = await prisma.user.findMany({ ...opts });
  return Response.json({ all, filtered, bounded, spread });
}
"#;
    let findings = run_at(
        loop_queries::check_loop_queries,
        "src/app/api/users/route.ts",
        source,
        Language::TypeScript,
    );
    assert_eq!(
        lines_and_severities(&findings),
        [(2, Severity::Warning), (3, Severity::Warning)]
    );
    assert!(
        run_at(
            loop_queries::check_loop_queries,
            "src/app/api/users/route.test.ts",
            source,
            Language::TypeScript,
        )
        .is_empty()
    );
}

#[test]
fn safe_33_type_adapter_is_hoisted_or_parameter_exempt() {
    let source = r#"import pydantic
from pydantic import TypeAdapter
USERS = TypeAdapter(list[str])
def bad_parse(raw: bytes) -> list[int]:
    return TypeAdapter(list[int]).validate_json(raw)
def bad_qualified(raw: bytes) -> dict[str, int]:
    return pydantic.TypeAdapter(dict[str, int]).validate_json(raw)
def dynamic_builder(model_type: type, raw: bytes) -> object:
    return TypeAdapter(model_type).validate_json(raw)
def dynamic_kw(schema: type, raw: bytes) -> object:
    return TypeAdapter(type=schema).validate_json(raw)
"#;
    let findings = run_at(
        pydantic_perf::check_pydantic_perf,
        "src/parsers.py",
        source,
        Language::Python,
    );
    assert_eq!(
        lines_and_severities(&findings),
        [(5, Severity::Warning), (7, Severity::Warning)]
    );
    assert!(findings[0].message.contains("recompiles its Rust schema"));
}

#[test]
fn safe_33_flags_double_serde_but_not_extra_json_options() {
    let source = r#"import json
import orjson
from json import dumps as jdumps, loads as jloads
def encode_bad(user: object) -> tuple[str, bytes, str]:
    a = json.dumps(user.model_dump())
    b = orjson.dumps(user.model_dump(mode='json'))
    c = jdumps(user.model_dump())
    return a, b, c
def decode_bad(User: object, raw: bytes) -> tuple[object, object, object]:
    a = User.model_validate(json.loads(raw))
    b = User.model_validate(orjson.loads(raw))
    c = User.model_validate(jloads(raw))
    return a, b, c
def good(User: object, user: object, raw: bytes, data: dict) -> tuple[str, object, str, object]:
    return user.model_dump_json(), User.model_validate_json(raw), json.dumps(data), User.model_validate(data)
"#;
    let findings = run_at(
        pydantic_perf::check_pydantic_perf,
        "src/serde.py",
        source,
        Language::Python,
    );
    assert_eq!(lines(&findings), [5, 7, 10, 11, 12]);
    assert!(findings[0].message.contains(".model_dump_json()"));
    assert!(findings[2].message.contains(".model_validate_json()"));

    let kwargs = "import json\ndef pretty(user):\n    return json.dumps(user.model_dump(), sort_keys=True)\n";
    assert!(py(pydantic_perf::check_pydantic_perf, kwargs).is_empty());
}

#[test]
fn safe_33_plain_str_secret_fields_on_base_settings() {
    let source = r#"import typing
from typing import Optional
from pydantic import Secret, SecretStr
from pydantic_settings import BaseSettings

class AppSettings(BaseSettings):
    password: str
    db_passwd: str = ""
    openai_api_key: str | None = None
    auth_token: Optional[str] = None
    STRIPE_WEBHOOK_SECRET: typing.Optional[str] = None
    signing_secret: None | str = None
    safe_secret: SecretStr
    safe_token: Secret[str]
    optional_key: SecretStr | None = None
    api_key_header: str = "X-API-Key"
    password_min_length: int = 12

class PlainConfig:
    password: str = "ignored"
"#;
    let findings = run_at(
        pydantic_perf::check_pydantic_perf,
        "src/settings.py",
        source,
        Language::Python,
    );
    assert_eq!(lines(&findings), [7, 8, 9, 10, 11, 12]);
    assert_eq!(
        findings[0].message,
        "secret field 'password' on BaseSettings should use 'pydantic.SecretStr' instead of plain 'str'"
    );
    assert!(findings[4].message.contains("STRIPE_WEBHOOK_SECRET"));
}

#[test]
fn safe_33_annotated_secrets_and_adapter_exemptions() {
    let source = r#"import json
import typing
from functools import lru_cache
from typing import Annotated
from pydantic import Field, TypeAdapter
from pydantic_settings import BaseSettings
def pretty(user: object) -> tuple[str, str]:
    return json.dumps(user.model_dump(), sort_keys=True), json.dumps(user.model_dump(), indent=2)
def dynamic_list(model: type, raw: bytes) -> object:
    return TypeAdapter(list[model]).validate_json(raw)
def with_default(raw: bytes, adapter: object = TypeAdapter(list[int])) -> object:
    return adapter.validate_json(raw)
@lru_cache
def get_adapter() -> TypeAdapter:
    return TypeAdapter(list[int])
class AppSettings(BaseSettings):
    api_key: Annotated[str, Field(min_length=1)]
    signing_secret: typing.Annotated[str | None, Field()] = None
"#;
    let findings = run_at(
        pydantic_perf::check_pydantic_perf,
        "src/perf_edges.py",
        source,
        Language::Python,
    );
    assert_eq!(
        lines_and_severities(&findings),
        [(17, Severity::Error), (18, Severity::Error)]
    );
    assert!(py_at(pydantic_perf::check_pydantic_perf, "tests/test_settings.py", source,).is_empty());
}

#[test]
fn safe_33_dynamic_field_defaults_use_default_factory_message() {
    let source = r#"from datetime import datetime
from pydantic import Field
class Model:
    created_at: datetime = Field(default=datetime.now())
"#;
    let findings = py(pydantic_perf::check_pydantic_perf, source);
    assert_eq!(lines_and_severities(&findings), [(4, Severity::Error)]);
    assert_eq!(
        findings[0].message,
        "Field(default=datetime.now()) evaluates once at class definition/import time instead of per instance; use default_factory="
    );
}
