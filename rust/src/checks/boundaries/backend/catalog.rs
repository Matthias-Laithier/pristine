use crate::checks::definitions::{CheckLanguages, FileCheck};

use super::common::{
    CACHES_CHECK_ID, FASTAPI_CHECK_ID, LOOPS_CHECK_ID, PYDANTIC_CHECK_ID, RESOURCES_CHECK_ID, SQLALCHEMY_CHECK_ID,
};

pub const FILE_CHECKS: &[FileCheck] = &[
    FileCheck {
        check_id: RESOURCES_CHECK_ID,
        title: "Per-Request and Uncached Backend Resources",
        summary: concat!(
            "Flags heavyweight database/cache/HTTP/SDK client or BaseSettings construction inside loops or route handlers, ",
            "and uncached BaseSettings provider functions missing @lru_cache/@cache. Rust reqwest/redis/sqlx pools and clients ",
            "in loops or HTTP handlers are included. Python tests, scripts/, and __main__.py plus Rust test scopes are exempt."
        ),
        languages: CheckLanguages::All,
        run: super::resources::lifecycle::check_resource_lifecycle,
    },
    FileCheck {
        check_id: CACHES_CHECK_ID,
        title: "Cache Bounds and Queue Backpressure",
        summary: concat!(
            "Flags Python @functools.cache/@lru_cache on async def or instance methods, unbounded @cache or @lru_cache(maxsize=None) ",
            "on parameterized functions (zero-argument caches are allowed), and unbounded asyncio.Queue / queue.*Queue instances missing a positive maxsize=. ",
            "Rust unbounded_channel/unbounded factories for tokio, crossbeam, flume, futures, and async_channel, ",
            "#[cached] attributes missing size/time, and Redis KEYS/.keys(\"*\") scans are included. ",
            "Python tests, Rust test scopes, and Cargo test targets are exempt."
        ),
        languages: CheckLanguages::All,
        run: super::resources::caches::check_cache_and_queues,
    },
    FileCheck {
        check_id: FASTAPI_CHECK_ID,
        title: "FastAPI Lifecycle, BackgroundTasks, and CORS Safety",
        summary: concat!(
            "FastAPI request-scoped deps in BackgroundTasks, deprecated @*.on_event, CORSMiddleware wildcard+credentials, unclosed ",
            "lifespan resources before yield, unbounded UploadFile.read(), broad except swallowing HTTPException, legacy default-arg ",
            "Depends/Query/Body/Path/Header/Cookie/Form/File syntax, and direct ORM model returns without response_model. Tests are exempt."
        ),
        languages: CheckLanguages::PythonOnly,
        run: super::fastapi::lifecycle::check_fastapi_lifecycle,
    },
    FileCheck {
        check_id: SQLALCHEMY_CHECK_ID,
        title: "SQLAlchemy Async Session and Pool Safety",
        summary: concat!(
            "SQLAlchemy async_sessionmaker or sessionmaker(class_=AsyncSession) missing expire_on_commit=False, create_engine / ",
            "create_async_engine missing pool_pre_ping=True (non-SQLite), relationship() using implicit lazy loading, unbounded .all() ",
            "queries in API route handlers, and session.commit() inside repository/DAL modules. Calls unpacking **kwargs and tests are exempt."
        ),
        languages: CheckLanguages::PythonOnly,
        run: super::sqlalchemy::sessions::check_sqlalchemy_async,
    },
    FileCheck {
        check_id: LOOPS_CHECK_ID,
        title: "Loop N+1 Database and Redis Queries",
        summary: concat!(
            "Database and Redis read queries inside Python for loops referencing loop targets (SQLAlchemy, asyncpg/psycopg, Redis ",
            "outside pipeline()), plus JS/TS awaited Prisma, Drizzle/SQL, Redis (error), and fetch (warning) N+1 calls inside ",
            "for/for..of/while loops, Rust DB/Redis (error) in for/while loops and reqwest (warning) in for loops, ",
            "and unbounded prisma.findMany() without take in route handlers (warning). Tests are exempt."
        ),
        languages: CheckLanguages::All,
        run: super::loops::classify::check_loop_queries,
    },
    FileCheck {
        check_id: PYDANTIC_CHECK_ID,
        title: "Pydantic v2 Hot-Path Performance and SecretStr",
        summary: "Function-scoped pydantic.TypeAdapter construction (exempt when given a function parameter), json/orjson double-serde round-trips with model_dump/model_validate, and plain str secret fields on BaseSettings. Tests are exempt.",
        languages: CheckLanguages::PythonOnly,
        run: super::pydantic::perf::check_pydantic_perf,
    },
];
