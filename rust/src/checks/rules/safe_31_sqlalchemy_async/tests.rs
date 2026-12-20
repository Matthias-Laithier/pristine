use crate::checks::boundaries::backend::test_support::{Severity, lines, lines_and_severities, py, py_at};
use crate::checks::rules::safe_31_sqlalchemy_async::sessions::check_sqlalchemy_async as run;

const SESSIONMAKERS: &str = r#"from sqlalchemy.ext.asyncio import AsyncSession, async_sessionmaker
from sqlalchemy.orm import sessionmaker
bad_a = async_sessionmaker(engine)
bad_b = async_sessionmaker(engine, expire_on_commit=True)
bad_c = sessionmaker(bind=engine, class_=AsyncSession)
good_a = async_sessionmaker(engine, expire_on_commit=False)
good_b = sessionmaker(bind=engine, class_=AsyncSession, expire_on_commit=False)
good_sync = sessionmaker(bind=sync_engine)
good_kwargs = async_sessionmaker(engine, **opts)
"#;

const ENGINES: &str = r#"from sqlalchemy import create_engine
from sqlalchemy.ext.asyncio import create_async_engine
bad_sync = create_engine('<SECRET>://localhost/app')
bad_async = create_async_engine(dsn, pool_pre_ping=False)
good_sync = create_engine('<SECRET>://localhost/app', pool_pre_ping=True)
good_async = create_async_engine(dsn, pool_pre_ping=True)
good_sqlite = create_engine('sqlite:///local.db')
good_async_sqlite = create_async_engine('sqlite+aiosqlite:///:memory:')
good_kwargs = create_async_engine(dsn, **engine_opts)
"#;

const UNPOOLED_ENGINES: &str = r#"from sqlalchemy import create_engine
from sqlalchemy.pool import NullPool, StaticPool
eng_a = create_engine('<SECRET>://localhost/app', poolclass=NullPool)
eng_b = create_engine('<SECRET>://localhost/app', poolclass=StaticPool)
"#;

const ASYNC_RELATIONSHIPS: &str = r#"from sqlalchemy.ext.asyncio import AsyncSession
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

const SYNC_RELATIONSHIPS: &str = "from sqlalchemy.orm import relationship\nclass User:\n    orders = relationship('Order')\n    roles = relationship('Role', lazy='joined')\n";

const ALIASED_SESSIONMAKER: &str =
    "import sqlalchemy.ext.asyncio as sa_async\nfactory = sa_async.async_sessionmaker(engine)\n";

const WRITE_ONLY_RELATIONSHIP: &str = r#"from sqlalchemy.ext.asyncio import AsyncSession
from sqlalchemy.orm import WriteOnlyMapped, relationship
class User:
    items: WriteOnlyMapped['Item'] = relationship()
"#;

const ROUTE_ALL: &str = r#"from fastapi import APIRouter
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

const REPOSITORY_COMMITS: &str = r#"class UserRepo:
    async def save(self, session, db, user) -> None:
        session.add(user)
        await session.commit()
        await db.commit()
        await session.flush()
"#;

const LOGIN_COMMIT: &str = "async def login(session) -> None:\n    await session.commit()\n";

#[test]
fn safe_31_engines_require_pre_ping_except_sqlite_and_special_pools() {
    assert_eq!(
        lines_and_severities(&py(run, ENGINES)),
        [(3, Severity::Warning), (4, Severity::Warning)]
    );
    assert!(py(run, UNPOOLED_ENGINES).is_empty());
}
#[test]
fn safe_31_relationship_severity_depends_on_async_import() {
    assert_eq!(
        lines_and_severities(&py(run, ASYNC_RELATIONSHIPS)),
        [(4, Severity::Error), (5, Severity::Error), (6, Severity::Error),]
    );
    assert_eq!(
        lines_and_severities(&py(run, SYNC_RELATIONSHIPS)),
        [(3, Severity::Warning)]
    );
}
#[test]
fn safe_31_aliases_write_only_mapped_and_tests() {
    let aliased = py(run, ALIASED_SESSIONMAKER);
    assert_eq!(lines_and_severities(&aliased), [(2, Severity::Error)]);
    assert!(py_at(run, "tests/test_db.py", ALIASED_SESSIONMAKER).is_empty());
    assert!(py(run, WRITE_ONLY_RELATIONSHIP).is_empty());
    assert_eq!(
        lines_and_severities(&py(run, SESSIONMAKERS)),
        [(3, Severity::Error), (4, Severity::Error), (5, Severity::Error),]
    );
}
#[test]
fn safe_31_route_all_tracks_bounded_and_unbounded_variables() {
    let findings = py_at(run, "app/api/users.py", ROUTE_ALL);
    assert_eq!(lines(&findings), [6, 7, 10]);
    assert!(findings[0].message.contains("unbounded .all() query"));
}
#[test]
fn safe_31_repository_commits_depend_on_normalized_project_root() {
    for path in [
        "app/repositories/users.py",
        "app/repos/users.py",
        "app/dal/users.py",
        "app/dao/users.py",
        "app/repository.py",
        "app/repo.py",
    ] {
        let findings = py_at(run, path, REPOSITORY_COMMITS);
        assert_eq!(lines(&findings), [4, 5], "{path}");
        assert!(findings[0].message.contains("flush()"));
    }
}
#[test]
fn safe_31_commit_outside_repository_directories_is_allowed() {
    for path in [
        "app/services/users.py",
        "repos/myproject/src/services/auth.py",
        "/Users/alice/repos/myproject/src/services/auth.py",
        "/Users/alice/repos/myproject/services/auth.py",
    ] {
        assert!(py_at(run, path, REPOSITORY_COMMITS).is_empty(), "{path}");
        assert!(py_at(run, path, LOGIN_COMMIT).is_empty(), "{path}");
    }
    let nested = py_at(run, "repos/myproject/src/repositories/users.py", LOGIN_COMMIT);
    assert_eq!(lines(&nested), [2]);
}
