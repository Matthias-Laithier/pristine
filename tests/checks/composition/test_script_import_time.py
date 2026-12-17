import pytest

from pristine.checks.composition.import_time_work.check import check_import_time_work
from pristine.reports.findings import Severity
from pristine.syntax.parsing import parse_file
from tests.conftest import RunPristine, rule_findings


@pytest.mark.parametrize("suffix", ["ts", "tsx", "js"])
def test_static_class_work_runs_during_import(run_pristine: RunPristine, suffix: str) -> None:
    source = """import fs from "node:fs";
class Settings {
    static region = fs.readFileSync("region");
    region = fs.readFileSync("later");
    static { fs.readFileSync("other"); }
    method(value = fs.readFileSync("default")) { return value; }
    [fs.readFileSync("key")]() {}
}
"""
    _, report = run_pristine({f"settings.{suffix}": source})
    assert rule_findings(report, "DEP-5") == [(3, "error"), (5, "error"), (7, "error")]


def test_instance_initializers_and_function_defaults_are_deferred(run_pristine: RunPristine) -> None:
    source = """import fs from "node:fs";
const callback = (value = fs.readFileSync("default")) => value;
class Settings {
    region = fs.readFileSync("region");
    method() { return fs.readFileSync("later"); }
}
"""
    _, report = run_pristine({"settings.ts": source})
    assert not rule_findings(report, "DEP-5")


def test_exempts_destructured_node_env_and_next_public_and_checks_main_guard_else() -> None:
    env_ts = (
        "const { NODE_ENV } = process.env;\n"
        "const { NODE_ENV: env = 'dev', NEXT_PUBLIC_API } = process.env;\n"
        "const { NODE_ENV: mode, SECRET_KEY } = process.env;\n"
    )
    findings = check_import_time_work(parse_file("src/env.ts", env_ts, "typescript"))
    assert [(f.line, f.severity) for f in findings] == [(3, Severity.ERROR)]

    py_else = (
        'import os\nif __name__ == "__main__":\n    os.getenv("MAIN_ONLY")\nelse:\n    VALUE = os.getenv("ON_IMPORT")\n'
    )
    py_findings = check_import_time_work(parse_file("src/mod.py", py_else, "python"))
    assert [(f.line, f.severity) for f in py_findings] == [(5, Severity.ERROR)]
