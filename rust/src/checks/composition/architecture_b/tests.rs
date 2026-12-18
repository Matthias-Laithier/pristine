mod dep12;
mod dep13;
mod dep14;
mod dep15;
pub(super) mod support;

use super::PATH_CHECKS;

#[test]
fn exports_all_four_checks_in_id_order() {
    let ids: Vec<&str> = PATH_CHECKS.iter().map(|check| check.check_id).collect();
    assert_eq!(ids, ["DEP-12", "DEP-13", "DEP-14", "DEP-15"]);
    assert_eq!(PATH_CHECKS[0].title, "Unreachable Production Modules");
    assert_eq!(PATH_CHECKS[1].title, "Scattered Contract Strings");
    assert_eq!(PATH_CHECKS[2].title, "Full-Stack API and Settings Parity");
    assert_eq!(PATH_CHECKS[3].title, "Declared Package Dependencies");
}
