from tests.conftest import RunPristine, rule_findings


def test_python_density_limits_are_inclusive(run_pristine: RunPristine) -> None:
    lines = [
        'a = "' + "é" * 294 + '"',
        'b = "' + "é" * 295 + '"',
        "c = [" + "0," * 20 + "]",
        "d = (\n" + "1," * 21 + "\n)",
        "e = [\n" + "2,\n" * 25 + "]",
    ]
    _, report = run_pristine({"data.py": "\n".join(lines) + "\n"})
    hits = rule_findings(report, "STR-25")
    assert hits == [(2, "error"), (5, "error")]


def test_python_bypasses_are_directives_not_strings(run_pristine: RunPristine) -> None:
    source = """# fmt: off
# fmt: on
a = 1  # fmt: skip
# ruff: noqa: F401, E501
b = 2  # noqa: E501
# noqa
# ruff: noqa
c = "# fmt: off"  # noqa: F401
# flake8: noqa: e501
"""
    _, report = run_pristine({"data.py": source})
    hits = rule_findings(report, "STR-30")
    assert hits == [(n, "error") for n in (1, 3, 4, 5, 6, 7, 9)]


def test_encoded_data_distinguishes_source_literals_from_runtime_inputs(run_pristine: RunPristine) -> None:
    records = "|".join(f"entry{i}:12345" for i in range(10))
    source = f'''from json import loads as decode
import orjson
DATA = '{{"width": 2}}'
config = Config.model_validate_json(DATA)
values = decode('[1, 2]')
options = orjson.loads(b'{{}}')
items = TypeAdapter(list[int]).validate_json('[1]')
fonts = """{records}""".strip().split("|")
other = decode(response.text)
valid = Config.model_validate_json(path.read_bytes())
names = "a|b|c".split("|")
scalar = decode('42')
'''
    _, report = run_pristine({"data.py": source, "tests/test_payload.py": source})
    hits = [f for f in report["findings"] if f["check_id"] == "STR-31"]
    assert [(f["path"], f["line"], f["severity"]) for f in hits] == [("data.py", n, "error") for n in range(4, 9)]


def test_static_strings_follow_aliases_in_their_defining_scope(run_pristine: RunPristine) -> None:
    source = """import json
raw = '{"width": 100}'
alias = raw
def config(raw):
    data: str = alias
    return json.loads(data)
def local():
    data = '{"height": 200}'
    return Config.model_validate(json.loads(data))
def other():
    return Config.model_validate_json((' [1' + ',2] ').strip())
def fonts():
    records = "a:1|b:2|c:3|d:4|e:5"
    return records.split("|")
"""
    _, report = run_pristine({"config.py": source})
    assert rule_findings(report, "STR-31") == [(6, "error"), (9, "error"), (11, "error"), (14, "error")]


def test_static_strings_stop_at_runtime_bindings(run_pristine: RunPristine) -> None:
    source = """import json
RAW = '[1]'
def parse(RAW: str):
    return json.loads(RAW)
def replace():
    data = '[1]'
    data = read()
    return json.loads(data)
def choose(flag):
    if flag:
        RAW = read()
    return json.loads(RAW)
def iterate(items):
    return [json.loads(RAW) for RAW in items]
def runtime():
    return json.loads('[1]' + read())
fonts = 'a:1|b:2|c:3|d:4'.split('|')
"""
    _, report = run_pristine({"config.py": source})
    assert rule_findings(report, "STR-31") == []
