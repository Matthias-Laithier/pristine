import pytest

from tests.conftest import RunPristine, rule_findings

CHECK_ID = "SAFE-1"

PY_MODULE_LEVEL_READS = """import os

INVOICE_BUCKET = os.environ["INVOICE_BUCKET"]
API_PREFIX = os.environ.get("API_PREFIX", "/api")
FALLBACK = os.getenv("FALLBACK_REGION")
HAS_KEY = "FEATURE_FLAG" in os.environ
ENV_ALIAS = os.environ
ALIASED = ENV_ALIAS["ALIASED_KEY"]
BOOT = helper(os.environ)

os.environ["WRITE_ONLY"] = "1"
os.environ.setdefault("DEFAULT_ONLY", "1")
os.environ.pop("DROP_ONLY", None)
del os.environ["DELETE_ONLY"]
NODE_OPTS = os.environ.get("NODE_OPTIONS")


class Client:
    API_KEY = os.environ["CLASS_KEY"]


os = object()
AFTER_SHADOW = os.environ["SAFE_KEY"]
"""

JS_MODULE_LEVEL_READS = """const API_URL = process.env.API_URL;
const { DB_URL, NODE_ENV, NEXT_RUNTIME } = process.env;
const HAS_KEY = "FEATURE_FLAG" in process.env;
const ENV_ALIAS = process.env;
const ALIASED = ENV_ALIAS.ALIASED_KEY;
const BOOT = helper(process.env);
const RUNTIME = process.env.NEXT_RUNTIME === "nodejs";

process.env.WRITE_ONLY = "1";
delete process.env.DELETE_ONLY;

class Client {
  apiKey = process.env.CLASS_KEY;
}
"""

PY_RUNNER_FORWARDING = """import os
from collections.abc import Mapping
from mcp import StdioServerParameters


def launch(env: Mapping[str, str], system, sup):
    StdioServerParameters(command="vx", args=["serve"], env=dict(os.environ))
    run(["uv", "sync"], env=os.environ.copy(), cwd=".")
    _run(["pytest"], env={**os.environ, "X": "1"}, check=False)
    _run_checked(["docker", "compose", "up"], env=os.environ.copy())
    system.run(["cli", "upgrade"], env=os.environ)
    sup.run("setup", ["make"], env=dict(os.environ), timeout=10)
    node_opts = env.get("NODE_OPTIONS")
    run("release", os.environ)
    run(["uv"], extra=os.environ)
    report("results", env=os.environ)
    return node_opts
"""

JS_RUNNER_FORWARDING = """import { exec, execFile } from "node:child_process";
import util, { promisify } from "node:util";

export async function launch(args: string[], nextEnv: NodeJS.ProcessEnv) {
  const execFileAsync = promisify(execFile);
  await promisify(execFile)("ps", args, { env: { ...process.env, LC_ALL: "C" } });
  await util.promisify(exec)("ps", { env: process.env });
  await execFileAsync("ps", args, { env: process.env });
  await electron.launch({ args, env: { ...process.env } });
  execve.call(process, "/bin/sh", args, nextEnv);
  execveThisProcess("/bin/sh", args, nextEnv);
  await sh("make", { cwd: ".", env: process.env, nothrow: true });
  await execute("pnpm", args, { env: { ...process.env } });
  await run({ program: "node", args, cwd: ".", env: nextEnv });
  await runInherited("node", args, { env: nextEnv });
  await run(process.env);
  await run("cmd", nextEnv);
  await run("cmd", { ...process.env });
  await run({ env: process.env, extra: process.env });
  await helper({ env: process.env });
}
"""


def test_python_module_level_reads_and_post_read_shadowing(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/bootstrap.py": PY_MODULE_LEVEL_READS})
    assert rule_findings(report, CHECK_ID) == [
        (3, "warning"),
        (4, "warning"),
        (5, "warning"),
        (6, "warning"),
        (8, "warning"),
        (9, "warning"),
        (19, "warning"),
    ]


def test_script_module_level_reads_and_next_runtime_exemption(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/bootstrap.ts": JS_MODULE_LEVEL_READS})
    assert rule_findings(report, CHECK_ID) == [
        (1, "warning"),
        (2, "warning"),
        (3, "warning"),
        (5, "warning"),
        (6, "warning"),
        (13, "warning"),
    ]


def test_python_subprocess_runners_and_node_options(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/runner.py": PY_RUNNER_FORWARDING})
    assert rule_findings(report, CHECK_ID) == [(14, "warning"), (15, "warning"), (16, "warning")]


def test_script_subprocess_runners_and_promisify(run_pristine: RunPristine) -> None:
    _, report = run_pristine({"app/runner.ts": JS_RUNNER_FORWARDING})
    assert rule_findings(report, CHECK_ID) == [
        (16, "warning"),
        (17, "warning"),
        (18, "warning"),
        (19, "warning"),
        (20, "warning"),
    ]


@pytest.mark.parametrize(
    ("path", "source", "expected"),
    [
        ("electron-builder.config.ts", "export const key = process.env.SIGNING_KEY;\n", []),
        ("frontend/cypress/unit/render-env.cy.ts", "renderEnv().should((env) => expect(env?.APP_NAME));\n", []),
        ("src/env.ts", "export const flag = process.env.SKIP_ENV_VALIDATION;\n", [(1, "warning")]),
        ("packages/py/env/src/env/app.py", "import os\nAPP = os.environ.get('DEPLOYMENT_NAME')\n", [(2, "warning")]),
    ],
)
def test_real_repo_path_boundaries_and_env_module_enforcement(
    run_pristine: RunPristine, path: str, source: str, expected: list[tuple[int, str]]
) -> None:
    _, report = run_pristine({path: source})
    assert rule_findings(report, CHECK_ID) == expected
