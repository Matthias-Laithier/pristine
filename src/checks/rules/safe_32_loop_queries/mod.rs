mod classify;
mod refs;
mod rust;
mod scan;
mod scopes;
mod script_calls;
mod scripts;

#[cfg(test)]
mod tests;

use crate::checks::boundaries::backend::common::LOOPS_CHECK_ID;
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;

pub const CHECK: FileCheck = FileCheck {
    check_id: LOOPS_CHECK_ID,
    anchor: FindingScope::Line,
    title: "Loop N+1 Database and Redis Queries",
    summary: concat!(
        "Database and Redis read queries inside Python for loops referencing loop targets (SQLAlchemy, asyncpg/psycopg, Redis ",
        "outside pipeline()), plus JS/TS awaited Prisma, Drizzle/SQL, Redis (error), and fetch (warning) N+1 calls inside ",
        "for/for..of/while loops, Rust SQLx/Diesel/tokio_postgres/rusqlite/Redis (outside redis::pipe()) in for/while loops (error) ",
        "and reqwest in for loops (warning), uncommitted SQLx write transactions (error), ",
        "and unbounded prisma.findMany() or Rust SQLx fetch_all()/Diesel load() without filter/limit in route handlers (warning). Tests are exempt."
    ),
    languages: CheckLanguages::All,
    run: classify::check_loop_queries,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/loops.rs",
    "use sqlx::PgPool;\nasync fn load_users(pool: &PgPool, ids: &[i64]) {\n    for id in ids {\n        let _ = sqlx::query(\"SELECT id FROM users WHERE id = $1\").bind(id).fetch_one(pool).await;\n    }\n}\n",
));
