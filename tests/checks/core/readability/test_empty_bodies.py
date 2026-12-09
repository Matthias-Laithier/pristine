from tests.conftest import RunPristine, rule_findings


def test_flags_docstring_only_classes_and_functions(run_pristine: RunPristine) -> None:
    source = (
        "class Empty:\n"
        '    """Doc."""\n'
        "\n"
        "def empty() -> None:\n"
        '    """Doc."""\n'
        "\n"
        "class WithMethod:\n"
        "    def run(self) -> None:\n"
        '        """Doc."""\n'
    )
    _, report = run_pristine({"empty.py": source})
    assert rule_findings(report, "STR-21") == [(1, "error"), (4, "error"), (8, "error")]


def test_allows_pass_ellipsis_and_real_code(run_pristine: RunPristine) -> None:
    source = (
        "class Marker:\n"
        "    pass\n"
        "\n"
        "def marker() -> None:\n"
        "    ...\n"
        "\n"
        "class Documented:\n"
        '    """Doc."""\n'
        "    pass\n"
        "\n"
        "def documented() -> None:\n"
        '    """Doc."""\n'
        "    ...\n"
        "\n"
        "def real() -> int:\n"
        "    return 1\n"
    )
    _, report = run_pristine({"bodies.py": source})
    assert rule_findings(report, "STR-21") == []


def test_flags_nested_and_framework_decorated_definitions(run_pristine: RunPristine) -> None:
    source = (
        "@mcp.tool()\n"
        "def published() -> None:\n"
        '    """Doc."""\n'
        "\n"
        "def outer() -> None:\n"
        "    class Inner:\n"
        '        """Doc."""\n'
        "    def inner() -> None:\n"
        '        """Doc."""\n'
    )
    _, report = run_pristine({"nested.py": source})
    assert rule_findings(report, "STR-21") == [(2, "error"), (6, "error"), (8, "error")]


def test_comments_do_not_make_a_docstring_only_body_non_empty(run_pristine: RunPristine) -> None:
    source = 'def empty() -> None:\n    """Doc."""\n    # a note\n'
    _, report = run_pristine({"comment.py": source})
    assert rule_findings(report, "STR-21") == [(1, "error")]


def test_one_line_bodies_with_pass_or_ellipsis_are_allowed(run_pristine: RunPristine) -> None:
    source = "class Marker: pass\ndef marker() -> None: ...\n"
    _, report = run_pristine({"one_line.py": source})
    assert rule_findings(report, "STR-21") == []


def test_ignores_empty_script_definitions(run_pristine: RunPristine) -> None:
    source = "class Empty {}\nfunction empty() {}\n"
    _, report = run_pristine({"empty.ts": source})
    assert rule_findings(report, "STR-21") == []
