mod calls;
mod queries;
mod sessions;

#[cfg(test)]
mod tests;

use crate::checks::boundaries::backend::common::SQLALCHEMY_CHECK_ID;
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;

pub const CHECK: FileCheck = FileCheck {
    check_id: SQLALCHEMY_CHECK_ID,
    anchor: FindingScope::Line,
    title: "SQLAlchemy Async Session and Pool Safety",
    summary: concat!(
        "SQLAlchemy async_sessionmaker or sessionmaker(class_=AsyncSession) missing expire_on_commit=False, create_engine / ",
        "create_async_engine missing pool_pre_ping=True (non-SQLite), relationship() using implicit lazy loading, unbounded .all() ",
        "queries in API route handlers, and session.commit() inside repository/DAL modules. Calls unpacking **kwargs and tests are exempt."
    ),
    languages: CheckLanguages::PythonOnly,
    run: sessions::check_sqlalchemy_async,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;
