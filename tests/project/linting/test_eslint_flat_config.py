import pytest

from tests.project.conftest import RunProject
from tests.project.linting.lint_cases import JAVASCRIPT_MAKEFILE, PACKAGE, lint_messages

VALID_VITE_FLAT_CONFIG = """
import js from '@eslint/js';
import globals from 'globals';
import reactHooks from 'eslint-plugin-react-hooks';
import reactRefresh from 'eslint-plugin-react-refresh';
import jsxA11y from 'eslint-plugin-jsx-a11y';
import tseslint from 'typescript-eslint';

export default tseslint.config(
  { ignores: ['dist'] },
  {
    extends: [
      js.configs.recommended,
      ...tseslint.configs.strictTypeChecked,
      reactHooks.configs['recommended-latest'],
      jsxA11y.flatConfigs.recommended,
    ],
    files: ['**/*.{ts,tsx}'],
    languageOptions: { ecmaVersion: 2020, globals: globals.browser },
    plugins: { 'react-refresh': reactRefresh },
    rules: {
      'react-refresh/only-export-components': ['warn', { allowConstantExport: true }],
      '@typescript-eslint/switch-exhaustiveness-check': 'error',
    },
  },
);
"""
VALID_TS_FLAT_CONFIG = """
import { defineConfig, globalIgnores } from 'eslint/config';
import tseslint from 'typescript-eslint';
import reactHooks from 'eslint-plugin-react-hooks';
import jsxA11y from 'eslint-plugin-jsx-a11y';

export default defineConfig([
  globalIgnores(['dist']),
  ...tseslint.configs.recommendedTypeChecked,
  reactHooks.configs.flat.recommended,
  jsxA11y.flatConfigs.strict,
  { rules: { '@typescript-eslint/switch-exhaustiveness-check': 'error' } },
]) satisfies unknown[];
"""
VALID_CJS_FLAT_CONFIG = """
const tseslint = require('typescript-eslint');
const reactHooks = require('eslint-plugin-react-hooks');
const jsxA11y = require('eslint-plugin-jsx-a11y');

module.exports = tseslint.config(
  ...tseslint.configs.strictTypeChecked,
  {
    rules: {
      ...reactHooks.configs.recommended.rules,
      ...jsxA11y.configs.recommended.rules,
      '@typescript-eslint/switch-exhaustiveness-check': 'error',
    },
  },
);
"""
VALID_MJS_FLAT_CONFIG = (
    "import ts from 'typescript-eslint';\nimport hooks from 'eslint-plugin-react-hooks';\n"
    "import a11y from 'eslint-plugin-jsx-a11y';\n"
    "const cfg = [...ts.configs.strictTypeChecked, hooks.configs['recommended-latest'], a11y.flatConfigs.recommended, "
    "{ rules: { '@typescript-eslint/switch-exhaustiveness-check': 'error' } }];\n"
    "export default cfg;\n"
)


def flat_files(filename: str, content: str) -> dict[str, str]:
    return {"package.json": PACKAGE, "Makefile": JAVASCRIPT_MAKEFILE, filename: content}


@pytest.mark.parametrize(
    ("filename", "content"),
    [
        ("eslint.config.js", VALID_VITE_FLAT_CONFIG),
        ("eslint.config.ts", VALID_TS_FLAT_CONFIG),
        ("eslint.config.cjs", VALID_CJS_FLAT_CONFIG),
        ("eslint.config.mjs", VALID_MJS_FLAT_CONFIG),
    ],
)
def test_static_flat_configs_pass_when_required_presets_are_enabled(
    run_project: RunProject, filename: str, content: str
) -> None:
    assert lint_messages(flat_files(filename, content), run_project) == []


@pytest.mark.parametrize(
    ("content", "expected_missing"),
    [
        (
            (
                "import tseslint from 'typescript-eslint';\nimport reactHooks from 'eslint-plugin-react-hooks';\n"
                "import jsxA11y from 'eslint-plugin-jsx-a11y';\n"
                "export default tseslint.config(...tseslint.configs.strictTypeChecked, "
                "reactHooks.configs['recommended-latest'], jsxA11y.flatConfigs.recommended, "
                "{ rules: { '@typescript-eslint/no-explicit-any': 'off', '@typescript-eslint/switch-exhaustiveness-check': 'error' } });\n"
            ),
            "@typescript-eslint/no-explicit-any",
        ),
        (
            (
                "import js from '@eslint/js';\nimport tseslint from 'typescript-eslint';\n"
                "export default [js.configs.recommended, ...tseslint.configs.recommended];\n"
            ),
            "@typescript-eslint/strict-type-checked, react-hooks, jsx-a11y",
        ),
        (
            (
                "import tseslint from 'typescript-eslint';\nimport reactHooks from 'eslint-plugin-react-hooks';\n"
                "export default [...tseslint.configs.strictTypeChecked, reactHooks.configs.recommended, "
                "{ rules: { '@typescript-eslint/switch-exhaustiveness-check': 'error' } }];\n"
            ),
            "jsx-a11y",
        ),
    ],
)
def test_static_flat_configs_report_missing_or_disabled_rules(
    run_project: RunProject, content: str, expected_missing: str
) -> None:
    [message] = lint_messages(flat_files("eslint.config.js", content), run_project)
    assert f"ESLint does not enable the required rule sets ({expected_missing})" in message


@pytest.mark.parametrize(
    "content",
    [
        "import { buildConfig } from './helper.js';\nexport default buildConfig({ strict: true });\n",
        "import shared from '@company/eslint-config';\nexport default [...shared];\n",
        (
            "import tseslint from 'typescript-eslint';\nexport default [...tseslint.configs.strictTypeChecked, "
            "{ rules: { '@typescript-eslint/no-explicit-any': dynamicSeverity } }];\n"
        ),
    ],
)
def test_dynamic_flat_configs_remain_verification_gaps(run_project: RunProject, content: str) -> None:
    _, report = run_project(flat_files("eslint.config.js", content))
    finding = next(finding for finding in report["findings"] if finding["check_id"] == "PROJ-3")
    assert finding["kind"] == "verification"
    assert finding["severity"] == "warning"
    assert "dynamic flat configuration" in finding["message"]


def test_flat_config_explicit_rules_without_preset_stays_unproved(run_project: RunProject) -> None:
    content = (
        "export default [{ rules: { '@typescript-eslint/no-floating-promises': 'error', "
        "'@typescript-eslint/no-explicit-any': 'error' } }];\n"
    )
    _, report = run_project(flat_files("eslint.config.js", content))
    finding = next(finding for finding in report["findings"] if finding["check_id"] == "PROJ-3")
    assert finding["kind"] == "verification"
    assert "do not prove the @typescript-eslint/strict-type-checked preset" in finding["message"]


def test_flat_config_typed_binding_no_semicolon_scoped_override_and_supported_precedence(
    run_project: RunProject,
) -> None:
    content = (
        "import ts from 'typescript-eslint'\n"
        "import hooks from 'eslint-plugin-react-hooks'\n"
        "import a11y from 'eslint-plugin-jsx-a11y'\n"
        "const cfg: Linter.Config[] = [\n"
        "  ...ts.configs.strictTypeChecked,\n"
        "  hooks.configs['recommended-latest'],\n"
        "  a11y.flatConfigs.recommended,\n"
        "  { rules: { '@typescript-eslint/switch-exhaustiveness-check': 'error' } },\n"
        "  { files: ['**/*.test.ts'], rules: { '@typescript-eslint/no-explicit-any': 'off' } },\n"
        "]\n"
        "export default cfg\n"
    )
    files = {**flat_files("eslint.config.mjs", content), "eslint.config.d.ts": "export default [];\n"}
    assert lint_messages(files, run_project) == []


@pytest.mark.parametrize(
    "content",
    [
        "export default " + "[" * 80 + "]" * 80 + ";\n",
        "export default [{ rules: { a: " + "9" * 5000 + " } }];\n",
        (
            "import ts from 'typescript-eslint';\n"
            "const cfg = [...ts.configs.strictTypeChecked];\n"
            "cfg.push({ rules: { '@typescript-eslint/no-explicit-any': 'off' } });\n"
            "export default cfg;\n"
        ),
    ],
)
def test_flat_config_bounds_depth_severity_and_post_declaration_mutations(
    run_project: RunProject, content: str
) -> None:
    _, report = run_project(flat_files("eslint.config.js", content))
    finding = next(finding for finding in report["findings"] if finding["check_id"] == "PROJ-3")
    assert finding["kind"] == "verification"
