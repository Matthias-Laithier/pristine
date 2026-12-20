mod python_async;
mod python_traps;

use super::check_python_pitfalls;
use crate::checks::boundaries::execution_b::test_support::{Python, parse};

#[test]
fn flags_mutable_default_argument() {
    let parsed = parse("app/service.py", Python, "def collect(items=[]):\n    return items\n");
    assert_eq!(check_python_pitfalls(&parsed).len(), 1);
}
