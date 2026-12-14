from pathlib import Path

import pytest

from pristine.checks.composition.architecture.declared_deps.check import CHECK_ID, check_declared_deps
from pristine.reports.findings import Finding, Severity
from tests.conftest import run_git


def _check_tree(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, files: dict[str, str], subset: list[str] | None = None
) -> list[Finding]:
    tmp_path.mkdir(parents=True, exist_ok=True)
    monkeypatch.chdir(tmp_path)
    for rel, content in files.items():
        target = tmp_path / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
    code_paths = [p for p in sorted(files) if p.endswith((".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs"))]
    return check_declared_deps(code_paths if subset is None else subset)


def test_flags_dev_dependency_as_error_and_undeclared_as_warning(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    pkg = (
        '{"name": "@acme/app", "dependencies": {"react": "^19"}, "peerDependencies": {"zod": "^3"}, '
        '"optionalDependencies": {"fsevents": "^2"}, "devDependencies": {"vitest": "^2", "@types/node": "^22"}}'
    )
    app_tsx = (
        'import React from "react";\nimport { z } from "zod/v4";\nimport fsevents from "fsevents";\n'
        'import { own } from "@acme/app/util";\nimport { describe } from "vitest";\n'
        'import type { Buffer } from "@types/node";\nimport axios from "axios/lib/core";\n'
        'import { missing } from "@scope/missing/sub";\n'
        "export const all = [React, z, fsevents, own, describe, axios, missing];\n"
    )
    findings = _check_tree(tmp_path, monkeypatch, {"package.json": pkg, "src/app.tsx": app_tsx})
    assert [(f.path, f.line, f.check_id, f.severity) for f in findings] == [
        ("src/app.tsx", 5, CHECK_ID, Severity.ERROR),
        ("src/app.tsx", 7, CHECK_ID, Severity.WARNING),
        ("src/app.tsx", 8, CHECK_ID, Severity.WARNING),
    ]
    assert "devDependency 'vitest'" in findings[0].message
    assert "undeclared package 'axios'" in findings[1].message
    assert "undeclared package '@scope/missing'" in findings[2].message


def test_skips_protocols_builtins_urls_asset_queries_and_tsconfig_aliases(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "package.json": '{"dependencies": {}}',
        "tsconfig.json": '{"compilerOptions": {"baseUrl": ".", "paths": {"@/*": ["src/*"], "~utils": ["src/u.ts"]}}}',
        "src/u.ts": "export const u = 1;\n",
        "src/components/Button.tsx": "export const Button = () => null;\n",
        "src/main.ts": (
            'import fs from "node:fs";\n'
            'import { readFile } from "fs/promises";\n'
            'import pwa from "virtual:pwa-register";\n'
            'import db from "bun:sqlite";\n'
            'import remote from "https://esm.sh/lodash";\n'
            'import rawSvg from "icons/a.svg?raw";\n'
            'import logoUrl from "icons/logo.png?url";\n'
            'import { Button } from "@/components/Button";\n'
            'import { u } from "~utils";\n'
            "export const refs = [fs, readFile, pwa, db, remote, rawSvg, logoUrl, Button, u];\n"
        ),
    }
    assert _check_tree(tmp_path, monkeypatch, files) == []


def test_exempts_configs_scripts_tests_stories_declarations_and_missing_manifest(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "package.json": '{"devDependencies": {"vitest": "^2.0.0"}}',
        "vite.config.ts": 'import { defineConfig } from "vitest";\nexport default defineConfig;\n',
        "scripts/build.ts": 'import { run } from "undeclared-tool";\nexport const r = run;\n',
        "src/app.test.ts": 'import { describe } from "vitest";\nexport const d = describe;\n',
        "src/app.spec.tsx": 'import { it } from "vitest";\nexport const i = it;\n',
        "src/Button.stories.tsx": 'import { Meta } from "storybook";\nexport const m = Meta;\n',
        "src/global.d.ts": 'import type { X } from "undeclared-types";\nexport type Y = X;\n',
        "tests/helper.ts": 'import { expect } from "vitest";\nexport const e = expect;\n',
    }
    assert _check_tree(tmp_path / "with_pkg", monkeypatch, files) == []

    no_pkg = tmp_path / "no_pkg"
    no_pkg.mkdir()
    run_git(no_pkg, "init")
    assert _check_tree(no_pkg, monkeypatch, {"src/index.ts": 'import x from "anything";\nexport const y = x;\n'}) == []


def test_uses_nearest_package_json_and_deduplicates_subpath_imports(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "package.json": '{"dependencies": {"vitest": "^2.0.0"}}',
        "packages/web/package.json": '{"dependencies": {"react": "^19.0.0"}, "devDependencies": {"vitest": "^2.0.0"}}',
        "packages/web/src/index.ts": (
            'import React from "react";\n'
            'import { vi } from "vitest";\n'
            'import { utils } from "vitest/utils";\n'
            "export const out = [React, vi, utils];\n"
        ),
    }
    findings = _check_tree(tmp_path, monkeypatch, files)
    assert [(f.path, f.line, f.severity) for f in findings] == [("packages/web/src/index.ts", 2, Severity.ERROR)]


def test_catch_all_wildcard_ts_path_only_exempts_existing_local_files(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    files = {
        "package.json": '{"dependencies": {}, "devDependencies": {"vitest": "^2.0.0"}}',
        "tsconfig.json": '{"compilerOptions": {"paths": {"*": ["./src/*"]}}}',
        "src/local_util.ts": "export const val = 1;\n",
        "src/app.ts": (
            'import { val } from "local_util";\n'
            'import { describe } from "vitest";\n'
            "export const out = [val, describe];\n"
        ),
    }
    findings = _check_tree(tmp_path, monkeypatch, files)
    assert [(f.path, f.line, f.severity) for f in findings] == [("src/app.ts", 2, Severity.ERROR)]
