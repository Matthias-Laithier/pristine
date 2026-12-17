mod async_blocking;
mod common;
mod http_responses;
mod manual_retries;
mod swallowed_failures;
mod task_ownership;
mod transport_safety;
mod unbounded_calls;
mod unbounded_fan_out;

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
mod tests {
    use super::*;

    #[test]
    fn exports_expected_file_check_metadata() {
        let ids: Vec<_> = FILE_CHECKS.iter().map(|check| check.check_id).collect();
        assert_eq!(
            ids,
            [
                "SAFE-3", "SAFE-4", "SAFE-5", "SAFE-7", "SAFE-8", "SAFE-17", "SAFE-18", "SAFE-19"
            ]
        );
    }
}
