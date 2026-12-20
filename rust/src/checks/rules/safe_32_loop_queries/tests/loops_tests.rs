use crate::checks::boundaries::backend::test_support::{Severity, lines, lines_and_severities, py, py_at, run_at, ts};
use crate::checks::rules::safe_32_loop_queries::classify::check_loop_queries as run;
use crate::syntax::Language;

const SESSION_QUERIES_IN_LOOP: &str = r#"from sqlalchemy import select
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

const DB_AND_REDIS_READS: &str = r#"import asyncpg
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

const EXEMPT_LOOPS: &str = r#"from itertools import batched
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

const PIPELINE_LOOPS: &str = r#"from redis.asyncio import Redis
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

const SELECT_VARIABLE_LOOP: &str = r#"from sqlalchemy import select
from sqlalchemy.orm import Session
def load(engine, ids: list[int], ys: list[int]) -> None:
    with Session(engine) as session:
        for	uid in ids:
            stmt = select(User).where(User.id == uid)
            session.execute(stmt)
            session.get(User, uid)
            session.execute(select(User).where(User.id.in_([uid for uid in ys])))
"#;

const REPO_FETCH_LOOP: &str =
    "def sync(repo, refs: list[str]) -> None:\n    for ref in refs:\n        repo.fetch(ref)\n";

const NESTED_FUNCTIONS: &str = r#"from sqlalchemy import select
def outer(session: AsyncSession, ids: list[int]) -> list[object]:
    for uid in ids:
        def deferred(target: int) -> object:
            return session.execute(select(User).where(User.id == target))
    return []
"#;

const CONN_FETCH_LOOP: &str = "for uid in ids:\n    conn.fetch('SELECT 1', uid)\n";

const AWAITED_LOOP_QUERIES: &str = r#"async function hydrate(ids: string[]) {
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

const UNBOUNDED_FIND_MANY: &str = r#"export async function GET() {
  const all = await prisma.user.findMany();
  const filtered = await prisma.user.findMany({ where: { active: true } });
  const bounded = await prisma.user.findMany({ where: { active: true }, take: 50 });
  const spread = await prisma.user.findMany({ ...opts });
  return Response.json({ all, filtered, bounded, spread });
}
"#;

#[test]
fn safe_32_flags_sqlalchemy_select_session_database_and_redis_reads() {
    let findings = py(run, SESSION_QUERIES_IN_LOOP);
    assert_eq!(lines(&findings), [6, 7, 8, 9]);
    assert!(findings.iter().all(|finding| finding.severity == Severity::Error));
    assert_eq!(lines(&py(run, DB_AND_REDIS_READS)), [6, 7, 8, 9, 10, 11, 12, 13]);
}
#[test]
fn safe_32_exempts_batches_slices_async_loops_and_pipelines() {
    assert!(py(run, EXEMPT_LOOPS).is_empty());
    assert!(py(run, PIPELINE_LOOPS).is_empty());
    assert!(py(run, NESTED_FUNCTIONS).is_empty());
    assert!(py_at(run, "tests/test_repo.py", CONN_FETCH_LOOP).is_empty());
}
#[test]
fn safe_32_tracks_select_variables_and_comprehension_rebinding() {
    assert_eq!(
        lines_and_severities(&py(run, SELECT_VARIABLE_LOOP)),
        [(7, Severity::Error), (8, Severity::Error)]
    );
    assert!(py(run, REPO_FETCH_LOOP).is_empty());
}
#[test]
fn safe_32_flags_typescript_awaited_loop_queries() {
    assert_eq!(
        lines_and_severities(&ts(run, AWAITED_LOOP_QUERIES)),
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
    let findings = run_at(
        run,
        "src/app/api/users/route.ts",
        UNBOUNDED_FIND_MANY,
        Language::TypeScript,
    );
    assert_eq!(
        lines_and_severities(&findings),
        [(2, Severity::Warning), (3, Severity::Warning)]
    );
    assert!(
        run_at(
            run,
            "src/app/api/users/route.test.ts",
            UNBOUNDED_FIND_MANY,
            Language::TypeScript,
        )
        .is_empty()
    );
}
