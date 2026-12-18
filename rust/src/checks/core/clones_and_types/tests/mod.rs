mod expansion;
mod script;
mod str10;
mod str22;
mod str23;
mod support;

use super::*;

#[test]
fn exports_the_three_clone_and_type_checks() {
    let ids: Vec<&str> = PATH_CHECKS.iter().map(|check| check.check_id).collect();
    assert_eq!(ids, ["STR-10", "STR-22", "STR-23"]);
    assert_eq!(PATH_CHECKS[0].title, "Identical Function Bodies");
    assert_eq!(PATH_CHECKS[1].title, "Structural Function Clones");
    assert_eq!(PATH_CHECKS[2].title, "Duplicate Type and Model Definitions");
}
