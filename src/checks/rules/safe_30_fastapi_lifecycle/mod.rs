mod background;
mod lifecycle;
mod lifespan;
mod orm;
mod params;
mod routes;

#[cfg(test)]
mod tests;

use crate::checks::boundaries::backend::common::FASTAPI_CHECK_ID;
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;

pub const CHECK: FileCheck = FileCheck {
    check_id: FASTAPI_CHECK_ID,
    anchor: FindingScope::Line,
    title: "FastAPI Lifecycle, BackgroundTasks, and CORS Safety",
    summary: concat!(
        "FastAPI request-scoped deps in BackgroundTasks, deprecated @*.on_event, CORSMiddleware wildcard+credentials, unclosed ",
        "lifespan resources before yield, unbounded UploadFile.read(), broad except swallowing HTTPException, legacy default-arg ",
        "Depends/Query/Body/Path/Header/Cookie/Form/File syntax, and direct ORM model returns without response_model. Tests are exempt."
    ),
    languages: CheckLanguages::PythonOnly,
    run: lifecycle::check_fastapi_lifecycle,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;
