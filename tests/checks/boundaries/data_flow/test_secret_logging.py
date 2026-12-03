from tests.conftest import RunPristine, rule_findings


def test_flags_logging_secrets_and_full_env_maps_in_python_and_ts(run_pristine: RunPristine) -> None:
    py_source = (
        "import logging\n"
        "import os\n"
        "logger = logging.getLogger(__name__)\n"
        "def connect(user_password: str, token_count: int) -> None:\n"
        "    logger.info('pwd=%s', user_password)\n"
        "    logger.debug('env=%s', os.environ)\n"
        "    logger.info('tokens=%d', token_count)\n"
    )
    ts_source = (
        "export function connect(clientSecret: string, tokenCount: number): void {\n"
        "  console.log('secret', clientSecret);\n"
        "  console.error(process.env);\n"
        "  console.info('count', tokenCount);\n"
        "}\n"
    )
    exit_code, report = run_pristine({"auth.py": py_source, "auth.ts": ts_source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-27") == [(5, "error"), (6, "error"), (2, "error"), (3, "error")]
