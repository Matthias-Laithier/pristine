from pristine.checks.boundaries.backend.loop_queries.check import CHECK
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import parse_file


def _run(source: str, path: str = "app/repo.py") -> list[Finding]:
    return CHECK.run(parse_file(path, source, "python"))


def test_flags_sqlalchemy_select_and_session_get_in_for_loops() -> None:
    source = (
        "from sqlalchemy import select\n"
        "from sqlalchemy.ext.asyncio import AsyncSession\n"
        "async def load_users(session: AsyncSession, user_ids: list[int]) -> list[object]:\n"
        "    out = []\n"
        "    for uid in user_ids:\n"
        "        res = await session.execute(select(User).where(User.id == uid))\n"
        "        one = await session.scalar(select(Profile).where(Profile.user_id == uid))\n"
        "        many = await session.scalars(select(Order).where(Order.user_id == uid))\n"
        "        got = await session.get(User, uid)\n"
        "        out.append((res, one, many, got))\n"
        "    return out\n"
    )
    findings = _run(source)
    assert [(f.line, f.severity) for f in findings] == [
        (6, Severity.ERROR),
        (7, Severity.ERROR),
        (8, Severity.ERROR),
        (9, Severity.ERROR),
    ]


def test_flags_asyncpg_fetch_and_redis_reads_in_for_loops() -> None:
    source = (
        "import asyncpg\n"
        "from redis.asyncio import Redis\n"
        "async def hydrate(conn: asyncpg.Connection, r: Redis, ids: list[str]) -> None:\n"
        "    client = Redis.from_url('redis://localhost')\n"
        "    for idx, user_id in enumerate(ids):\n"
        "        await conn.fetch('SELECT * FROM orders WHERE user_id = $1', user_id)\n"
        "        await conn.fetchrow('SELECT * FROM users WHERE id = $1', user_id)\n"
        "        await conn.fetchval('SELECT count(*) FROM items WHERE id = $1', user_id)\n"
        "        await r.get(f'user:{user_id}')\n"
        "        await r.hget('profiles', user_id)\n"
        "        await client.hgetall(user_id)\n"
        "        await client.exists(user_id)\n"
        "        await client.smembers(f'roles:{user_id}')\n"
    )
    findings = _run(source)
    assert [f.line for f in findings] == [6, 7, 8, 9, 10, 11, 12, 13]
    assert all(f.severity == Severity.ERROR for f in findings)


def test_exempts_range_batched_chunked_slices_async_for_and_while() -> None:
    source = (
        "from itertools import batched\n"
        "from more_itertools import chunked\n"
        "from sqlalchemy import select\n"
        "async def safe_loops(session: AsyncSession, conn: object, items: list[int], n: int) -> None:\n"
        "    for i in range(n):\n"
        "        await session.get(User, i)\n"
        "    for group in batched(items, 50):\n"
        "        await session.execute(select(User).where(User.id.in_(group)))\n"
        "    for group in chunked(items, 50):\n"
        "        await conn.fetch('SELECT * FROM u WHERE id = ANY($1)', group)\n"
        "    for item in items[0:10]:\n"
        "        await session.get(User, item)\n"
        "    async for uid in stream:\n"
        "        await session.get(User, uid)\n"
        "    while items:\n"
        "        await session.get(User, items.pop())\n"
    )
    assert _run(source) == []


def test_exempts_redis_pipeline_and_non_redis_dict_get_and_unrelated_args() -> None:
    source = (
        "from redis.asyncio import Redis\n"
        "async def clean_ops(r: Redis, cache: dict[str, int], session: AsyncSession, keys: list[str]) -> None:\n"
        "    async with r.pipeline() as pipe:\n"
        "        for key in keys:\n"
        "            pipe.get(key)\n"
        "    for key in keys:\n"
        "        async with r.pipeline() as pipe:\n"
        "            pipe.hgetall(key)\n"
        "        val = cache.get(key)\n"
        "        await session.execute(select(User).where(User.active == True))\n"
        "    for id in keys:\n"
        "        await session.execute(select(User).where(User.id == other_id))\n"
    )
    assert _run(source) == []


def test_skips_nested_functions_and_test_paths() -> None:
    source = (
        "from sqlalchemy import select\n"
        "def outer(session: AsyncSession, ids: list[int]) -> list[object]:\n"
        "    for uid in ids:\n"
        "        def deferred(target: int) -> object:\n"
        "            return session.execute(select(User).where(User.id == target))\n"
        "    return []\n"
    )
    assert _run(source) == []
    bad = "for uid in ids:\n    conn.fetch('SELECT 1', uid)\n"
    assert _run(bad, path="tests/test_repo.py") == []


def test_loop_queries_handles_two_line_select_session_with_tab_for_non_db_fetch_and_comprehension_rebinding() -> None:
    non_db = "def sync(repo, refs: list[str]) -> None:\n    for ref in refs:\n        repo.fetch(ref)\n"
    assert _run(non_db) == []

    sa_source = (
        "from sqlalchemy import select\n"
        "from sqlalchemy.orm import Session\n"
        "def load(engine, ids: list[int], ys: list[int]) -> None:\n"
        "    with Session(engine) as session:\n"
        "        for\tuid in ids:\n"
        "            stmt = select(User).where(User.id == uid)\n"
        "            session.execute(stmt)\n"
        "            session.get(User, uid)\n"
        "            session.execute(select(User).where(User.id.in_([uid for uid in ys])))\n"
    )
    findings = _run(sa_source)
    assert [(f.line, f.severity) for f in findings] == [(7, Severity.ERROR), (8, Severity.ERROR)]


def _run_ts(source: str, path: str = "src/service.ts") -> list[Finding]:
    return CHECK.run(parse_file(path, source, "typescript"))


def test_flags_ts_prisma_drizzle_sql_redis_and_fetch_in_loops() -> None:
    source = (
        "async function hydrate(ids: string[]) {\n"
        "  for (const id of ids) {\n"
        "    await prisma.user.findUnique({ where: { id } });\n"
        "    await db.select().from(users).where(eq(users.id, id));\n"
        "    await pool.query('SELECT * FROM u WHERE id = $1', [id]);\n"
        "    await redis.get(`user:${id}`);\n"
        "    await fetch(`/api/users/${id}`);\n"
        "  }\n"
        "  for (let i = 0; i < ids.length; i++) {\n"
        "    await prisma.user.findFirst({ where: { id: ids[i] } });\n"
        "  }\n"
        "  while (queue.length > 0) {\n"
        "    const item = queue.pop();\n"
        "    await prisma.item.count({ where: { id: item } });\n"
        "  }\n"
        "}\n"
    )
    findings = _run_ts(source)
    assert [(f.line, f.severity) for f in findings] == [
        (3, Severity.ERROR),
        (4, Severity.ERROR),
        (5, Severity.ERROR),
        (6, Severity.ERROR),
        (7, Severity.WARNING),
        (10, Severity.ERROR),
        (14, Severity.ERROR),
    ]


def test_flags_unbounded_prisma_find_many_in_route_handlers_and_exempts_bounded() -> None:
    source = (
        "export async function GET() {\n"
        "  const all = await prisma.user.findMany();\n"
        "  const filtered = await prisma.user.findMany({ where: { active: true } });\n"
        "  const bounded = await prisma.user.findMany({ where: { active: true }, take: 50 });\n"
        "  const spread = await prisma.user.findMany({ ...opts });\n"
        "  return Response.json({ all, filtered, bounded, spread });\n"
        "}\n"
    )
    findings = _run_ts(source, path="src/app/api/users/route.ts")
    assert [(f.line, f.severity) for f in findings] == [
        (2, Severity.WARNING),
        (3, Severity.WARNING),
    ]
    assert _run_ts(source, path="src/app/api/users/route.test.ts") == []
