use super::CHECK;
use crate::checks::core::test_support::{finding_lines, run_python_check};

const WRITES: &str = "__all__ = ['one']\n__all__ += ['two']\nglobals()[\"__all__\"] = []\n__all__.append('three')\nsetattr(mod, \"__all__\", [])\nfrom .sub import exports as __all__\ndel __all__\n";
const MUTATIONS: &str = "__all__ += [\"a\"]\n__all__[0] = \"b\"\n__all__.append(\"c\")\n__all__.extend([\"d\"])\n__all__.insert(0, \"e\")\n__all__.sort()\nmod.__all__ = [\"f\"]\nmod.__all__ += [\"g\"]\nmod.__all__.append(\"h\")\n";
const DYNAMIC: &str = "globals()[\"__all__\"] = [\"a\"]\nlocals()[\"__all__\"] = [\"b\"]\nvars(mod)[\"__all__\"] = [\"c\"]\nmod.__dict__[\"__all__\"] = [\"d\"]\nglobals().setdefault(\"__all__\", [\"e\"])\nsetattr(mod, \"__all__\", [\"f\"])\ndelattr(mod, \"__all__\")\n";
const REBINDS: &str = "from .sub import __all__\nfrom .sub import exports as __all__\ndel __all__\ndel __all__[0]\ndel mod.__all__\ndel globals()[\"__all__\"]\n";
const ASSIGNMENTS: &str = "__all__ = [\"one\"]\n__all__: list[str] = [\"two\"]\n__all__: tuple[str, ...]\nother = __all__ = [\"three\"]\n__all__, extra = [\"four\"], 1\nif (__all__ := [\"five\"]):\n    pass\n";

fn assert_dunder_lines(path: &str, source: &str, expected: Vec<usize>) {
    assert_eq!(finding_lines(&run_python_check(&CHECK, path, source)), expected);
}

#[test]
fn flags_assignments_mutations_deletions_and_imports() {
    assert_dunder_lines("exports.py", WRITES, (1..=7).collect());
    assert!(run_python_check(&CHECK, "exports.py", "EXPORT_LIST = \"__all__\"\n").is_empty());
}

#[test]
fn covers_annotated_unpacked_walrus_and_dynamic_writes() {
    assert_dunder_lines("exports.py", ASSIGNMENTS, (1..=6).collect());
    assert_dunder_lines("mutate.py", MUTATIONS, (1..=9).collect());
    assert_dunder_lines("dynamic.py", DYNAMIC, (1..=7).collect());
    assert_dunder_lines("rebind.py", REBINDS, (1..=6).collect());
}
