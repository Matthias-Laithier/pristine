from tests.conftest import RunPristine, rule_findings


def test_flags_simple_match_statements(run_pristine: RunPristine) -> None:
    source = (
        "def one(value: int) -> None:\n"
        "    match value:\n"
        "        case 1:\n"
        "            print('one')\n"
        "\n"
        "def two(value: int) -> None:\n"
        "    match value:\n"
        "        case 1:\n"
        "            print('one')\n"
        "        case _:\n"
        "            print('other')\n"
        "\n"
        "def constants(value: str) -> None:\n"
        "    match value:\n"
        "        case 'a':\n"
        "            print('a')\n"
        "        case 'b':\n"
        "            print('b')\n"
        "        case 'c':\n"
        "            print('c')\n"
        "        case _:\n"
        "            print('other')\n"
    )
    _, report = run_pristine({"flow.py": source})
    assert rule_findings(report, "STR-26") == [(2, "error"), (7, "error"), (14, "error")]


def test_match_finding_recommends_if_elif_else(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"flow.py": "match VALUE:\n    case 1:\n        pass\n"})
    messages = [finding["message"] for finding in report["findings"] if finding["check_id"] == "STR-26"]
    assert len(messages) == 1
    assert "if/elif/else" in messages[0]


def test_flags_match_without_space(run_pristine: RunPristine) -> None:
    source = "match(VALUE):\n    case 1:\n        pass\n"
    _, report = run_pristine({"flow.py": source})
    assert rule_findings(report, "STR-26") == [(1, "error")]


def test_flags_sequence_and_mapping_patterns(run_pristine: RunPristine) -> None:
    source = (
        "def shape(value: object) -> str:\n"
        "    match value:\n"
        "        case [first, second]:\n"
        "            return f'{first}{second}'\n"
        "        case {'key': inner}:\n"
        "            return str(inner)\n"
        "        case _:\n"
        "            return 'other'\n"
    )
    _, report = run_pristine({"flow.py": source})
    assert rule_findings(report, "STR-26") == [(2, "error")]


def test_flags_class_and_guarded_patterns(run_pristine: RunPristine) -> None:
    source = (
        "class Point:\n"
        "    x: int = 0\n"
        "    y: int = 0\n"
        "\n"
        "\n"
        "def point(value: object) -> str:\n"
        "    match value:\n"
        "        case Point(x=0, y=0):\n"
        "            return 'origin'\n"
        "        case Point(x=0, y=height) if height > 0:\n"
        "            return 'axis'\n"
        "        case _:\n"
        "            return 'other'\n"
    )
    _, report = run_pristine({"flow.py": source})
    assert rule_findings(report, "STR-26") == [(7, "error")]


def test_flags_nested_match_statements(run_pristine: RunPristine) -> None:
    source = (
        "def resolve(value: object) -> None:\n"
        "    match value:\n"
        "        case [inner]:\n"
        "            match inner:\n"
        "                case {'key': found}:\n"
        "                    print(found)\n"
        "                case _:\n"
        "                    print('none')\n"
        "        case _:\n"
        "            print('other')\n"
    )
    _, report = run_pristine({"flow.py": source})
    assert rule_findings(report, "STR-26") == [(2, "error"), (4, "error")]


def test_flags_module_level_async_method_and_test_matches(run_pristine: RunPristine) -> None:
    production = (
        "match STATE:\n"
        "    case 1:\n"
        "        pass\n"
        "\n"
        "\n"
        "async def resolve(value: object) -> None:\n"
        "    match value:\n"
        "        case _:\n"
        "            pass\n"
        "\n"
        "\n"
        "class Router:\n"
        "    def route(self, value: object) -> None:\n"
        "        match value:\n"
        "            case _:\n"
        "                pass\n"
    )
    test = "def test_route(value: object) -> None:\n    match value:\n        case _:\n            pass\n"
    _, report = run_pristine({"flow.py": production, "tests/test_flow.py": test})
    assert sorted(rule_findings(report, "STR-26")) == [(1, "error"), (2, "error"), (7, "error"), (14, "error")]


def test_ignores_soft_keyword_match_identifiers(run_pristine: RunPristine) -> None:
    source = (
        "import re\n"
        "\n"
        "match = 1\n"
        "\n"
        "\n"
        "def match(value: int) -> int:\n"
        "    return value\n"
        "\n"
        "\n"
        "class match:\n"
        "    pass\n"
        "\n"
        "\n"
        "def scan(text: str) -> bool:\n"
        "    return re.match('a', text) is not None\n"
        "\n"
        "\n"
        "def dispatch(matcher: object) -> None:\n"
        "    matcher.match()\n"
    )
    _, report = run_pristine({"identifiers.py": source})
    assert rule_findings(report, "STR-26") == []


def test_ignores_match_text_in_strings_and_if_chains(run_pristine: RunPristine) -> None:
    strings = 'PATTERN = """match x:\n    case 1:\n        pass\n"""\n'
    branches = (
        "def kind(value: int) -> str:\n"
        "    if value == 1:\n"
        "        return 'one'\n"
        "    elif value == 2:\n"
        "        return 'two'\n"
        "    else:\n"
        "        return 'other'\n"
    )
    _, report = run_pristine({"strings.py": strings, "branches.py": branches})
    assert rule_findings(report, "STR-26") == []


def test_ignores_switch_and_match_calls_in_scripts(run_pristine: RunPristine) -> None:
    script = (
        "export function route(value: string): string {\n"
        "  switch (value) {\n"
        "    case 'a':\n"
        "      return value.match(/a/)?.join('') ?? 'none';\n"
        "    default:\n"
        "      return 'other';\n"
        "  }\n"
        "}\n"
    )
    component = (
        "export function Label({ value }: { value: string }) {\n"
        "  return <span>{value.match(/a/) ? 'yes' : 'no'}</span>;\n"
        "}\n"
    )
    _, report = run_pristine({"route.ts": script, "label.tsx": component})
    assert rule_findings(report, "STR-26") == []
