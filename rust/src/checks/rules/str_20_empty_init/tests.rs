use super::CHECK;
use crate::checks::core::test_support::{finding_lines, run_python_check};

const INIT: &str = "\"\"\"Package facade.\"\"\"\nfrom pkg.core import run\nDEFAULT_LIMIT = 10\n";

#[test]
fn empty_init_rules() {
    for &(path, source, expected) in &[
        ("pkg/__init__.py", INIT, &[1usize, 2, 3][..]),
        ("pkg/__init__.py", "# marker\n", &[]),
        ("migrations/__init__.py", INIT, &[]),
        ("pkg/module.py", INIT, &[]),
    ] {
        assert_eq!(
            finding_lines(&run_python_check(&CHECK, path, source)),
            expected,
            "{path}"
        );
    }
}
