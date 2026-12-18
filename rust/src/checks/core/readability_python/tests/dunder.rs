use super::parsing::{lines, run};

const WRITES: &str = concat!(
    "__all__ = ['one']\n",
    "__all__ += ['two']\n",
    "globals()[\"__all__\"] = []\n",
    "__all__.append('three')\n",
    "setattr(mod, \"__all__\", [])\n",
    "from .sub import exports as __all__\n",
    "del __all__\n",
);
const MUTATIONS: &str = concat!(
    "__all__ += [\"a\"]\n",
    "__all__[0] = \"b\"\n",
    "__all__.append(\"c\")\n",
    "__all__.extend([\"d\"])\n",
    "__all__.insert(0, \"e\")\n",
    "__all__.sort()\n",
    "mod.__all__ = [\"f\"]\n",
    "mod.__all__ += [\"g\"]\n",
    "mod.__all__.append(\"h\")\n",
);
const DYNAMIC: &str = concat!(
    "globals()[\"__all__\"] = [\"a\"]\n",
    "locals()[\"__all__\"] = [\"b\"]\n",
    "vars(mod)[\"__all__\"] = [\"c\"]\n",
    "mod.__dict__[\"__all__\"] = [\"d\"]\n",
    "globals().setdefault(\"__all__\", [\"e\"])\n",
    "setattr(mod, \"__all__\", [\"f\"])\n",
    "delattr(mod, \"__all__\")\n",
);
const REBINDS: &str = concat!(
    "from .sub import __all__\n",
    "from .sub import exports as __all__\n",
    "del __all__\n",
    "del __all__[0]\n",
    "del mod.__all__\n",
    "del globals()[\"__all__\"]\n",
);
const ASSIGNMENTS: &str = concat!(
    "__all__ = [\"one\"]\n",
    "__all__: list[str] = [\"two\"]\n",
    "__all__: tuple[str, ...]\n",
    "other = __all__ = [\"three\"]\n",
    "__all__, extra = [\"four\"], 1\n",
    "if (__all__ := [\"five\"]):\n",
    "    pass\n",
);

fn assert_dunder_lines(path: &str, source: &str, expected: Vec<usize>) {
    assert_eq!(lines(&run(path, source, "STR-27")), expected);
}

#[test]
fn flags_assignments_mutations_deletions_and_imports() {
    assert_dunder_lines("exports.py", WRITES, (1..=7).collect());
    assert!(run("exports.py", "EXPORT_LIST = \"__all__\"\n", "STR-27").is_empty());
}

#[test]
fn covers_annotated_unpacked_walrus_and_dynamic_writes() {
    assert_dunder_lines("exports.py", ASSIGNMENTS, (1..=6).collect());
    assert_dunder_lines("mutate.py", MUTATIONS, (1..=9).collect());
    assert_dunder_lines("dynamic.py", DYNAMIC, (1..=7).collect());
    assert_dunder_lines("rebind.py", REBINDS, (1..=6).collect());
}
