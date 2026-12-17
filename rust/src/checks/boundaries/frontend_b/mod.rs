mod agent_patterns;
mod common;
mod query_safety;
mod render_safety;
mod router_and_ui;

#[cfg(test)]
mod tests;

use crate::checks::definitions::FileCheck;

pub const FILE_CHECKS: &[FileCheck] = &[
    render_safety::CHECK,
    query_safety::CHECK,
    router_and_ui::CHECK,
    agent_patterns::CHECK,
];
