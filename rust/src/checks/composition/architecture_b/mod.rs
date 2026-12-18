#[cfg(test)]
macro_rules! fixtures {
    ($($path:literal => $source:expr),* $(,)?) => {
        &[$(($path, $source)),*]
    };
}
#[cfg(test)]
macro_rules! cases {
    ($($label:literal => ($($value:expr),* $(,)?)),* $(,)?) => {
        &[$(($label, $($value),*)),*]
    };
}

mod common;
mod contract_strings;
mod dead_modules;
mod declared_deps;
mod fullstack_parity;

pub use contract_strings::extract_contract_hits;

#[cfg(test)]
mod tests;

use crate::checks::definitions::PathCheck;

pub const PATH_CHECKS: &[PathCheck] = &[
    dead_modules::CHECK,
    contract_strings::CHECK,
    fullstack_parity::CHECK,
    declared_deps::CHECK,
];
