import json

import pytest

from tests.project.conftest import RunProject
from tests.project.linting.lint_cases import JAVASCRIPT_MAKEFILE, lint_messages

BIOME_PACKAGE = json.dumps(
    {
        "engines": {"node": ">=22"},
        "dependencies": {"react": "19"},
        "devDependencies": {"@biomejs/biome": "1.9", "typescript": "5"},
        "scripts": {"check": "biome check . && tsc --noEmit"},
    }
)


def biome_files(config: str, filename: str = "biome.json", extra: dict[str, str] | None = None) -> dict[str, str]:
    return {
        "package.json": BIOME_PACKAGE,
        "Makefile": JAVASCRIPT_MAKEFILE,
        "tsconfig.json": json.dumps({"compilerOptions": {"strict": True, "noUncheckedIndexedAccess": True}}),
        filename: config,
        **(extra or {}),
    }


def test_biome_json_and_jsonc_pass_with_recommended_rules(run_project: RunProject) -> None:
    jsonc = '{\n  // Biome strict defaults\n  "linter": { "enabled": true, "rules": { "recommended": true, } },\n}\n'
    assert (
        lint_messages(biome_files('{"linter": {"enabled": true, "rules": {"recommended": true}}}'), run_project) == []
    )
    assert lint_messages(biome_files(jsonc, filename="biome.jsonc"), run_project) == []


@pytest.mark.parametrize(
    ("config", "expected"),
    [
        (
            {"linter": {"enabled": True, "rules": {"recommended": True, "suspicious": {"noExplicitAny": "off"}}}},
            "noExplicitAny",
        ),
        (
            {
                "linter": {
                    "rules": {
                        "recommended": True,
                        "correctness": {"useExhaustiveDependencies": "off"},
                        "a11y": {"recommended": False},
                    }
                }
            },
            "useExhaustiveDependencies, a11y",
        ),
        (
            {"linter": {"enabled": True, "rules": {"recommended": False}}},
            "recommended, noExplicitAny, useExhaustiveDependencies, a11y",
        ),
        ({"linter": {"enabled": False, "rules": {"recommended": True}}}, "linter.enabled"),
        (
            {"linter": {"rules": {"recommended": True, "a11y": "off"}}},
            "a11y",
        ),
    ],
)
def test_biome_rejects_disabled_or_missing_rule_sets(
    run_project: RunProject, config: dict[str, object], expected: str
) -> None:
    [message] = lint_messages(biome_files(json.dumps(config)), run_project)
    assert f"Biome does not enable the required rule sets ({expected})" in message


def test_biome_extends_handles_local_and_external_bases(run_project: RunProject) -> None:
    local_base = {"config/biome.base.json": json.dumps({"linter": {"rules": {"recommended": True}}})}
    assert lint_messages(biome_files('{"extends": ["./config/biome.base.json"]}', extra=local_base), run_project) == []
    _, report = run_project(biome_files('{"extends": ["@company/biome-config"]}'))
    finding = next(finding for finding in report["findings"] if finding["check_id"] == "PROJ-3")
    assert finding["kind"] == "verification"
    assert "not a local file" in finding["message"]


@pytest.mark.parametrize(
    "config",
    [
        {"linter": {"enabled": True}},
        {"linter": {"rules": {"recommended": False, "all": True}}},
        {
            "linter": {
                "rules": {
                    "recommended": True,
                    "suspicious": {"noExplicitAny": "on"},
                    "a11y": {"recommended": False, "all": True},
                }
            }
        },
    ],
)
def test_biome_accepts_omitted_recommended_all_override_and_on_severity(
    run_project: RunProject, config: dict[str, object]
) -> None:
    assert lint_messages(biome_files(json.dumps(config)), run_project) == []
