from pristine.checks.boundaries.backend.sqlalchemy_async import CHECK
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import parse_file


def _run(source: str, path: str = "app/db.py") -> list[Finding]:
    return CHECK.run(parse_file(path, source, "python"))


def test_flags_async_sessionmaker_missing_expire_on_commit_false() -> None:
    source = (
        "from sqlalchemy.ext.asyncio import AsyncSession, async_sessionmaker\n"
        "from sqlalchemy.orm import sessionmaker\n"
        "bad_a = async_sessionmaker(engine)\n"
        "bad_b = async_sessionmaker(engine, expire_on_commit=True)\n"
        "bad_c = sessionmaker(bind=engine, class_=AsyncSession)\n"
        "good_a = async_sessionmaker(engine, expire_on_commit=False)\n"
        "good_b = sessionmaker(bind=engine, class_=AsyncSession, expire_on_commit=False)\n"
        "good_sync = sessionmaker(bind=sync_engine)\n"
        "good_kwargs = async_sessionmaker(engine, **opts)\n"
    )
    findings = _run(source)
    assert [(f.line, f.severity) for f in findings] == [
        (3, Severity.ERROR),
        (4, Severity.ERROR),
        (5, Severity.ERROR),
    ]


def test_flags_engines_missing_pool_pre_ping_and_exempts_sqlite_and_kwargs() -> None:
    source = (
        "from sqlalchemy import create_engine\n"
        "from sqlalchemy.ext.asyncio import create_async_engine\n"
        "bad_sync = create_engine('postgresql://localhost/app')\n"
        "bad_async = create_async_engine(dsn, pool_pre_ping=False)\n"
        "good_sync = create_engine('postgresql://localhost/app', pool_pre_ping=True)\n"
        "good_async = create_async_engine(dsn, pool_pre_ping=True)\n"
        "good_sqlite = create_engine('sqlite:///local.db')\n"
        "good_async_sqlite = create_async_engine('sqlite+aiosqlite:///:memory:')\n"
        "good_kwargs = create_async_engine(dsn, **engine_opts)\n"
    )
    findings = _run(source)
    assert [(f.line, f.severity) for f in findings] == [(3, Severity.WARNING), (4, Severity.WARNING)]


def test_flags_implicit_lazy_relationship_as_error_in_async_module() -> None:
    source = (
        "from sqlalchemy.ext.asyncio import AsyncSession\n"
        "from sqlalchemy.orm import relationship\n"
        "class User:\n"
        "    orders = relationship('Order')\n"
        "    items = relationship('Item', lazy='select')\n"
        "    tags = relationship('Tag', lazy=True)\n"
        "    roles = relationship('Role', lazy='selectin')\n"
        "    profile = relationship('Profile', lazy='joined')\n"
        "    audit = relationship('Audit', lazy='raise')\n"
        "    logs = relationship('Log', lazy='noload')\n"
        "    dynamic = relationship('Dyn', **rel_kwargs)\n"
    )
    findings = _run(source)
    assert [(f.line, f.severity) for f in findings] == [
        (4, Severity.ERROR),
        (5, Severity.ERROR),
        (6, Severity.ERROR),
    ]


def test_flags_implicit_lazy_relationship_as_warning_in_sync_module() -> None:
    source = (
        "from sqlalchemy.orm import relationship\n"
        "class User:\n"
        "    orders = relationship('Order')\n"
        "    roles = relationship('Role', lazy='joined')\n"
    )
    findings = _run(source)
    assert [(f.line, f.severity) for f in findings] == [(3, Severity.WARNING)]


def test_skips_test_paths_and_aliased_imports_work() -> None:
    source = "import sqlalchemy.ext.asyncio as sa_async\nfactory = sa_async.async_sessionmaker(engine)\n"
    assert [(f.line, f.severity) for f in _run(source)] == [(2, Severity.ERROR)]
    assert _run(source, path="tests/test_db.py") == []


def test_exempts_null_pool_static_pool_and_write_only_mapped_relationships() -> None:
    source = (
        "from sqlalchemy import create_engine\n"
        "from sqlalchemy.ext.asyncio import AsyncSession\n"
        "from sqlalchemy.orm import WriteOnlyMapped, relationship\n"
        "from sqlalchemy.pool import NullPool, StaticPool\n"
        "eng_a = create_engine('postgresql://localhost/app', poolclass=NullPool)\n"
        "eng_b = create_engine('postgresql://localhost/app', poolclass=StaticPool)\n"
        "class User:\n"
        "    items: WriteOnlyMapped['Item'] = relationship()\n"
    )
    assert _run(source) == []
