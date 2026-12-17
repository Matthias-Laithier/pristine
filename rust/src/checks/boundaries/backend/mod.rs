mod cache_and_queues;
mod common;
mod fastapi_lifecycle;
mod fastapi_lifespan;
mod fastapi_orm;
mod fastapi_routes;
mod loop_queries;
mod loop_scopes;
mod loop_scripts;
mod pydantic_perf;
mod resource_lifecycle;
mod settings_providers;
mod sqlalchemy_async;
mod sqlalchemy_queries;

#[cfg(test)]
mod tests;

use crate::checks::definitions::{CheckLanguages, FileCheck};

pub const FILE_CHECKS: &[FileCheck] = &[
    FileCheck {
        check_id: resource_lifecycle::CHECK_ID,
        title: "Per-Request and Uncached Backend Resources",
        summary: "Flags heavyweight database/cache/HTTP/SDK client or BaseSettings construction inside loops or FastAPI route handlers, and uncached BaseSettings provider functions missing @lru_cache/@cache. Tests, scripts/, and __main__.py are exempt.",
        languages: CheckLanguages::PythonOnly,
        run: resource_lifecycle::check_resource_lifecycle,
    },
    FileCheck {
        check_id: cache_and_queues::CHECK_ID,
        title: "Cache Bounds and Queue Backpressure",
        summary: "Flags Python @functools.cache/@lru_cache on async def or instance methods, unbounded @cache or @lru_cache(maxsize=None) on parameterized functions (zero-argument caches are allowed), and unbounded asyncio.Queue / queue.*Queue instances missing a positive maxsize= outside tests.",
        languages: CheckLanguages::PythonOnly,
        run: cache_and_queues::check_cache_and_queues,
    },
    FileCheck {
        check_id: fastapi_lifecycle::CHECK_ID,
        title: "FastAPI Lifecycle, BackgroundTasks, and CORS Safety",
        summary: "FastAPI request-scoped deps in BackgroundTasks, deprecated @*.on_event, CORSMiddleware wildcard+credentials, unclosed lifespan resources before yield, unbounded UploadFile.read(), broad except swallowing HTTPException, legacy default-arg Depends/Query/Body/Path/Header/Cookie/Form/File syntax, and direct ORM model returns without response_model. Tests are exempt.",
        languages: CheckLanguages::PythonOnly,
        run: fastapi_lifecycle::check_fastapi_lifecycle,
    },
    FileCheck {
        check_id: sqlalchemy_async::CHECK_ID,
        title: "SQLAlchemy Async Session and Pool Safety",
        summary: "SQLAlchemy async_sessionmaker or sessionmaker(class_=AsyncSession) missing expire_on_commit=False, create_engine / create_async_engine missing pool_pre_ping=True (non-SQLite), relationship() using implicit lazy loading, unbounded .all() queries in API route handlers, and session.commit() inside repository/DAL modules. Calls unpacking **kwargs and tests are exempt.",
        languages: CheckLanguages::PythonOnly,
        run: sqlalchemy_async::check_sqlalchemy_async,
    },
    FileCheck {
        check_id: loop_queries::CHECK_ID,
        title: "Loop N+1 Database and Redis Queries",
        summary: "Database and Redis read queries inside Python for loops referencing loop targets (SQLAlchemy, asyncpg/psycopg, Redis outside pipeline()), plus JS/TS awaited Prisma, Drizzle/SQL, Redis (error), and fetch (warning) N+1 calls inside for/for..of/while loops, and unbounded prisma.findMany() without take in route handlers (warning). Tests are exempt.",
        languages: CheckLanguages::All,
        run: loop_queries::check_loop_queries,
    },
    FileCheck {
        check_id: pydantic_perf::CHECK_ID,
        title: "Pydantic v2 Hot-Path Performance and SecretStr",
        summary: "Function-scoped pydantic.TypeAdapter construction (exempt when given a function parameter), json/orjson double-serde round-trips with model_dump/model_validate, and plain str secret fields on BaseSettings. Tests are exempt.",
        languages: CheckLanguages::PythonOnly,
        run: pydantic_perf::check_pydantic_perf,
    },
];
