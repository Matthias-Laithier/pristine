pub mod backdoors;
pub mod boundary_parsing;
pub mod common;
pub mod injection;
pub mod interpolated_logs;
pub mod pydantic;
pub mod scattered_settings;
pub mod secret_logging;
pub mod security_hygiene;

use crate::checks::definitions::FileCheck;

pub const FILE_CHECKS: &[FileCheck] = &[
    scattered_settings::SCATTERED_SETTINGS,
    injection::INJECTION,
    interpolated_logs::INTERPOLATED_LOGS,
    boundary_parsing::BOUNDARY_PARSING,
    pydantic::PYDANTIC_V1,
    secret_logging::SECRET_LOGGING,
    backdoors::TEST_BACKDOORS,
    security_hygiene::SECURITY_HYGIENE,
];
