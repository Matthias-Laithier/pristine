use super::super::check_python_pitfalls;
use crate::checks::boundaries::execution_b::test_support::{E, Python, W, case, run};

const MUTABLE_DEFAULTS: &str = include_str!("fixtures/mutable_defaults.py.txt");
const LATE_BINDING: &str = include_str!("fixtures/late_binding.py.txt");
const LEGACY_IMPORTS: &str = include_str!("fixtures/legacy_imports.py.txt");
const TEST_FILE_PITFALLS: &str = include_str!("fixtures/test_file_pitfalls.py.txt");
const UNCHAINED_RAISES: &str = include_str!("fixtures/unchained_raises.py.txt");

#[test]
fn safe40_late_binding_and_import_cases() {
    case! { check_python_pitfalls, "app/service.py", Python, MUTABLE_DEFAULTS, [(6, E), (6, E), (6, E), (6, E), (6, E), (10, E), (14, W)], [(0, "parameter 'a'"), (5, "dataclass field 'items'"), (6, "class attribute 'cache'")] };
    case! { check_python_pitfalls, "app/service.py", Python, LATE_BINDING, [(2, W), (6, W), (7, W), (8, W)], [(0, "loop variable 'x'"), (3, "closure 'inner'")] };
    case! { check_python_pitfalls, "app/service.py", Python, LEGACY_IMPORTS, [(2, E), (3, E), (4, E), (5, E), (6, E), (7, E), (9, E)], [(0, "imports legacy package 'pytz'"), (6, "inline import inside function 'bad_inline'")] };
    case! { check_python_pitfalls, "tests/test_pitfalls.py", Python, TEST_FILE_PITFALLS, [(1, E)], [(0, "legacy package 'pytz'")] };
    assert_eq!(
        run(check_python_pitfalls, "tests/test_legacy.py", LEGACY_IMPORTS, Python).len(),
        6
    );
    case! { check_python_pitfalls, "app/service.py", Python, UNCHAINED_RAISES, [(4, W), (16, W)], [(0, "without chaining"), (1, "redundant try/except")] };
}
