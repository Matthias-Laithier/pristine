import json

import pytest

from tests.project.conftest import RunProject
from tests.project.linting.lint_cases import (
    ANY_RULE,
    BASE_PRESET_RULES,
    PACKAGE,
    REACT_PRESETS,
    STRICT_PRESET,
    eslint_config,
    lint_messages,
    with_typescript_config,
)

ESLINT_FIX = (
    "enable @typescript-eslint/strict-type-checked, no-floating-promises, no-explicit-any, "
    "no-misused-promises, and switch-exhaustiveness-check (plus react-hooks and jsx-a11y in React projects)"
)


def eslint_shortfall_message(missing: str) -> str:
    return f"ESLint does not enable the required rule sets ({missing}); {ESLINT_FIX}"


def test_eslint_requires_the_actual_strict_preset(run_project: RunProject) -> None:
    files = with_typescript_config(eslint_config([*REACT_PRESETS, STRICT_PRESET]))
    assert lint_messages(files, run_project) == []


def test_eslint_rejects_missing_react_rule_sets(run_project: RunProject) -> None:
    files = with_typescript_config(eslint_config([STRICT_PRESET]))
    assert lint_messages(files, run_project) == [eslint_shortfall_message("react-hooks, jsx-a11y")]


def test_eslint_rejects_boolean_rule_severities(run_project: RunProject) -> None:
    files = with_typescript_config(eslint_config([STRICT_PRESET], {ANY_RULE: True}))
    assert lint_messages(files, run_project) == [
        eslint_shortfall_message("@typescript-eslint/no-explicit-any, react-hooks, jsx-a11y")
    ]


def test_eslint_checks_package_config_without_the_dependency(run_project: RunProject) -> None:
    package = json.loads(PACKAGE)
    del package["devDependencies"]["eslint"]
    del package["dependencies"]["react"]
    package["eslintConfig"] = {
        "extends": [STRICT_PRESET],
        "rules": {ANY_RULE: "off", "react-hooks/rules-of-hooks": "off", "jsx-a11y/alt-text": "off"},
    }
    makefile = (
        'dev:\n\tnpm start\ncheck:\n\ttest -z "$$(prettier --check .)"\n\teslint .\n\ttsc --noEmit\ncheck-all: check\n'
    )
    files = {
        "package.json": json.dumps(package),
        "Makefile": makefile,
        "tsconfig.json": json.dumps({"compilerOptions": {"strict": True, "noUncheckedIndexedAccess": True}}),
    }
    assert lint_messages(files, run_project) == [eslint_shortfall_message("@typescript-eslint/no-explicit-any")]


def test_eslint_flat_config_is_explicitly_unverifiable(run_project: RunProject) -> None:
    files = {
        **with_typescript_config(eslint_config([STRICT_PRESET], {ANY_RULE: "error"})),
        "eslint.config.json": "",
    }
    _, report = run_project(files)
    finding = next(finding for finding in report["findings"] if finding["check_id"] == "PROJ-3")
    assert finding["kind"] == "verification"
    assert finding["message"] == (
        "cannot verify that the ESLint rule sets are configured: eslint.config.json uses a configuration mode "
        "pristine does not statically support"
    )


@pytest.mark.parametrize(
    ("files", "expected"),
    [
        (
            with_typescript_config(eslint_config([STRICT_PRESET], {ANY_RULE: [0, {"fixToNull": True}]})),
            [eslint_shortfall_message("@typescript-eslint/no-explicit-any, react-hooks, jsx-a11y")],
        ),
        (
            with_typescript_config(eslint_config([STRICT_PRESET, REACT_PRESETS[0]])),
            [eslint_shortfall_message("jsx-a11y")],
        ),
        (
            with_typescript_config(eslint_config([], {rule: "error" for rule in BASE_PRESET_RULES})),
            [
                (
                    "cannot verify that the ESLint rule sets are configured: the explicit rules do not prove the "
                    "@typescript-eslint/strict-type-checked preset"
                )
            ],
        ),
        (
            with_typescript_config(
                eslint_config([STRICT_PRESET, *REACT_PRESETS], {ANY_RULE: ["error", {"fixToNull": True}]})
            ),
            [],
        ),
        (
            with_typescript_config(
                eslint_config(
                    [STRICT_PRESET, *REACT_PRESETS],
                    {
                        "@typescript-eslint/no-misused-promises": "off",
                        "@typescript-eslint/switch-exhaustiveness-check": 0,
                    },
                )
            ),
            [
                eslint_shortfall_message(
                    "@typescript-eslint/no-misused-promises, @typescript-eslint/switch-exhaustiveness-check"
                )
            ],
        ),
        (
            {
                **with_typescript_config(eslint_config([STRICT_PRESET, *REACT_PRESETS])),
                "eslint.config.js": "export default []\n",
            },
            [eslint_shortfall_message("@typescript-eslint/strict-type-checked, react-hooks, jsx-a11y")],
        ),
        (
            {
                **with_typescript_config(eslint_config([STRICT_PRESET, *REACT_PRESETS])),
                "eslint.config.js": "import { createConfig } from './helper.js';\nexport default createConfig();\n",
            },
            [
                (
                    "cannot verify that the ESLint rule sets are configured: eslint.config.js uses dynamic flat "
                    "configuration that pristine cannot statically verify"
                )
            ],
        ),
    ],
)
def test_eslint_rule_proofs(run_project: RunProject, files: dict[str, str], expected: list[str]) -> None:
    assert lint_messages(files, run_project) == expected


@pytest.mark.parametrize(
    ("config", "warns"),
    [
        ({"extends": [STRICT_PRESET, *REACT_PRESETS], "reportUnusedDisableDirectives": False}, True),
        ({"extends": [STRICT_PRESET, *REACT_PRESETS], "reportUnusedDisableDirectives": "off"}, True),
        ({"extends": [STRICT_PRESET, *REACT_PRESETS], "reportUnusedDisableDirectives": True}, False),
    ],
)
def test_eslint_legacy_report_unused_disable_directives(
    run_project: RunProject, config: dict[str, object], *, warns: bool
) -> None:
    _, report = run_project(with_typescript_config(json.dumps(config)))
    warnings = [
        finding["message"]
        for finding in report["findings"]
        if finding["check_id"] == "PROJ-3" and finding["severity"] == "warning"
    ]
    assert bool(warnings) is warns
    if warns:
        assert "reportUnusedDisableDirectives" in warnings[0]


@pytest.mark.parametrize(
    ("extra_block", "warns"),
    [
        ("{ linterOptions: { reportUnusedDisableDirectives: 'off' } }", True),
        ("{ linterOptions: { reportUnusedDisableDirectives: false } }", True),
        ("{ linterOptions: { reportUnusedDisableDirectives: 0 } }", True),
        ("{ linterOptions: { reportUnusedDisableDirectives: 'warn' } }", False),
        ("{ files: ['**/*.test.ts'], linterOptions: { reportUnusedDisableDirectives: 'off' } }", False),
    ],
)
def test_eslint_flat_report_unused_disable_directives(
    run_project: RunProject, extra_block: str, *, warns: bool
) -> None:
    content = (
        "import tseslint from 'typescript-eslint';\nimport reactHooks from 'eslint-plugin-react-hooks';\n"
        "import jsxA11y from 'eslint-plugin-jsx-a11y';\n"
        "export default [...tseslint.configs.strictTypeChecked, reactHooks.configs['recommended-latest'], "
        f"jsxA11y.flatConfigs.recommended, {extra_block}];\n"
    )
    _, report = run_project({**with_typescript_config(eslint_config([])), "eslint.config.js": content})
    warnings = [
        finding["message"]
        for finding in report["findings"]
        if finding["check_id"] == "PROJ-3" and finding["severity"] == "warning"
    ]
    assert bool(warnings) is warns
