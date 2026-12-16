from tests.conftest import RunPristine, rule_findings

CHECK_ID = "STR-27"


def test_flags_direct_annotated_chained_unpacked_and_walrus_assignments(run_pristine: RunPristine) -> None:
    source = (
        '__all__ = ["one"]\n'
        '__all__: list[str] = ["two"]\n'
        "__all__: tuple[str, ...]\n"
        'other = __all__ = ["three"]\n'
        '__all__, extra = ["four"], 1\n'
        'if (__all__ := ["five"]):\n'
        "    pass\n"
    )
    _, report = run_pristine({"exports.py": source})
    assert rule_findings(report, CHECK_ID) == [
        (1, "error"),
        (2, "error"),
        (3, "error"),
        (4, "error"),
        (5, "error"),
        (6, "error"),
    ]


def test_finding_message_explains_direct_imports_and_underscore_privacy(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"exports.py": '__all__ = ["send"]\n'})
    messages = [finding["message"] for finding in report["findings"] if finding["check_id"] == CHECK_ID]
    assert len(messages) == 1
    assert "owning module" in messages[0]
    assert "leading underscore" in messages[0]


def test_flags_mutations_subscripts_and_attribute_writes(run_pristine: RunPristine) -> None:
    source = (
        '__all__ += ["a"]\n'
        '__all__[0] = "b"\n'
        '__all__.append("c")\n'
        '__all__.extend(["d"])\n'
        '__all__.insert(0, "e")\n'
        "__all__.sort()\n"
        'mod.__all__ = ["f"]\n'
        'mod.__all__ += ["g"]\n'
        'mod.__all__.append("h")\n'
    )
    _, report = run_pristine({"mutate.py": source})
    assert rule_findings(report, CHECK_ID) == [(line, "error") for line in range(1, 10)]


def test_flags_dynamic_namespace_and_setattr_writes(run_pristine: RunPristine) -> None:
    source = (
        'globals()["__all__"] = ["a"]\n'
        'locals()["__all__"] = ["b"]\n'
        'vars(mod)["__all__"] = ["c"]\n'
        'mod.__dict__["__all__"] = ["d"]\n'
        'globals().setdefault("__all__", ["e"])\n'
        'setattr(mod, "__all__", ["f"])\n'
        'delattr(mod, "__all__")\n'
    )
    _, report = run_pristine({"dynamic.py": source})
    assert rule_findings(report, CHECK_ID) == [(line, "error") for line in range(1, 8)]


def test_flags_deletions_and_imports_binding_dunder_all(run_pristine: RunPristine) -> None:
    source = (
        "from .sub import __all__\n"
        "from .sub import exports as __all__\n"
        "del __all__\n"
        "del __all__[0]\n"
        "del mod.__all__\n"
        'del globals()["__all__"]\n'
    )
    _, report = run_pristine({"rebind.py": source})
    assert rule_findings(report, CHECK_ID) == [(line, "error") for line in range(1, 7)]


def test_flags_everywhere_including_init_stubs_scopes_and_tests(run_pristine: RunPristine) -> None:
    scoped = 'def build() -> None:\n    __all__ = ["inner"]\n\nclass Box:\n    __all__ = ["attr"]\n'
    _, report = run_pristine(
        {
            "pkg/__init__.py": '__all__ = ["send"]\n',
            "pkg/api.pyi": '__all__: list[str] = ["send"]\n',
            "pkg/scoped.py": scoped,
            "tests/test_pkg.py": 'def test_exports() -> None:\n    __all__ = ["x"]\n',
        }
    )
    findings = [(f["path"], f["line"], f["severity"]) for f in report["findings"] if f["check_id"] == CHECK_ID]
    assert sorted(findings) == [
        ("pkg/__init__.py", 1, "error"),
        ("pkg/api.pyi", 1, "error"),
        ("pkg/scoped.py", 2, "error"),
        ("pkg/scoped.py", 5, "error"),
        ("tests/test_pkg.py", 2, "error"),
    ]


def test_ignores_strings_comments_introspection_and_similar_names(run_pristine: RunPristine) -> None:
    source = (
        "from third_party import __all__ as third_party_exports\n"
        "\n"
        'EXPORT_LIST = "__all__"\n'
        'SAMPLE = """__all__ = ["a"]"""\n'
        "all_names = []\n"
        "__all_items__ = []\n"
        "\n"
        "def inspect_module(mod: object) -> object:\n"
        '    if hasattr(mod, "__all__"):\n'
        '        return getattr(mod, "__all__", None)\n'
        "    return mod.__all__\n"
        "\n"
        "def copy_exports(mod: object) -> list[str]:\n"
        "    return list(third_party_exports) + [name for name in mod.__all__]\n"
    )
    _, report = run_pristine({"introspect.py": source})
    assert rule_findings(report, CHECK_ID) == []


def test_ignores_javascript_and_typescript_files(run_pristine: RunPristine) -> None:
    _, report = run_pristine(
        {"exports.ts": 'export const __all__ = ["a"];\n', "exports.js": 'const __all__ = ["a"];\n'}
    )
    assert rule_findings(report, CHECK_ID) == []
