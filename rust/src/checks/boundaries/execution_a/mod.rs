mod async_blocking;
mod common;
mod http_responses;
mod manual_retries;
mod rust_paths;
mod swallowed_failures;
mod task_ownership;
mod transport_safety;
mod unbounded_calls;
mod unbounded_fan_out;

#[cfg(test)]
mod test_support;

use crate::checks::definitions::FileCheck;

pub const FILE_CHECKS: &[FileCheck] = &[
    unbounded_calls::CHECK,
    swallowed_failures::CHECK,
    task_ownership::CHECK,
    async_blocking::CHECK,
    unbounded_fan_out::CHECK,
    http_responses::CHECK,
    manual_retries::CHECK,
    transport_safety::CHECK,
];

#[cfg(test)]
mod tests;
