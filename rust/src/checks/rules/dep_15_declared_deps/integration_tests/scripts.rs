use super::{check_dep15_cases, run};
use crate::checks::composition::architecture_b::tests::support::{RepoCase, Severity, cases, fixtures, git_repo, repo};

static SCRIPT_CASES: &[RepoCase<'static>] = cases![
    "dep15-scripts" => (fixtures![
            "package.json" => concat!(
                "{\"name\": \"@acme/app\", \"dependencies\": {\"react\": \"^19\"}, ",
                "\"peerDependencies\": {\"zod\": \"^3\"}, \"optionalDependencies\": {\"fsevents\": \"^2\"}, ",
                "\"devDependencies\": {\"vitest\": \"^2\", \"@types/node\": \"^22\"}}"
            ),
            "src/app.tsx" => concat!(
                "import React from \"react\";\nimport { z } from \"zod/v4\";\nimport fsevents from \"fsevents\";\n",
                "import { own } from \"@acme/app/util\";\nimport { describe } from \"vitest\";\n",
                "import type { Buffer } from \"@types/node\";\nimport axios from \"axios/lib/core\";\n",
                "import { missing } from \"@scope/missing/sub\";\n",
                "export const all = [React, z, fsevents, own, describe, axios, missing];\n"
            ),
        ],
        &[
            ("src/app.tsx", 5, Severity::Error),
            ("src/app.tsx", 7, Severity::Warning),
            ("src/app.tsx", 8, Severity::Warning),
        ],
    ),
    "dep15-aliases" => (fixtures![
            "package.json" => "{\"dependencies\": {}, \"devDependencies\": {\"vitest\": \"^2\"}}",
            "tsconfig.json" => "{\"compilerOptions\": {\"baseUrl\": \".\", \"paths\": {\"@/*\": [\"src/*\"], \"~utils\": [\"src/u.ts\"], \"*\": [\"./src/*\"]}}}",
            "src/u.ts" => "export const u = 1;\n",
            "src/local_util.ts" => "export const val = 1;\n",
            "src/components/Button.tsx" => "export const Button = () => null;\n",
            "src/app.ts" => concat!(
                "import fs from \"node:fs\";\nimport { readFile } from \"fs/promises\";\n",
                "import rawSvg from \"icons/a.svg?raw\";\nimport { Button } from \"@/components/Button\";\n",
                "import { u } from \"~utils\";\nimport { val } from \"local_util\";\n",
                "import { describe } from \"vitest\";\n",
                "export const out = [fs, readFile, rawSvg, Button, u, val, describe];\n"
            ),
        ],
        &[("src/app.ts", 7, Severity::Error)],
    ),
    "dep15-nearest" => (fixtures![
            "package.json" => "{\"dependencies\": {\"vitest\": \"^2\"}}",
            "packages/web/package.json" => "{\"dependencies\": {\"react\": \"^19\"}, \"devDependencies\": {\"vitest\": \"^2\"}}",
            "packages/web/src/index.ts" => concat!(
                "import React from \"react\";\nimport { vi } from \"vitest\";\n",
                "import { utils } from \"vitest/utils\";\nexport const out = [React, vi, utils];\n"
            ),
        ],
        &[("packages/web/src/index.ts", 2, Severity::Error)],
    ),
    "dep15-exemptions" => (fixtures![
            "package.json" => "{\"devDependencies\": {\"vitest\": \"^2\"}}",
            "vite.config.ts" => "import { defineConfig } from \"vitest\";\nexport default defineConfig;\n",
            "scripts/build.ts" => "import { run } from \"undeclared-tool\";\nexport const r = run;\n",
            "src/app.test.ts" => "import { describe } from \"vitest\";\nexport const d = describe;\n",
            "src/Button.stories.tsx" => "import { Meta } from \"storybook\";\nexport const m = Meta;\n",
            "src/global.d.ts" => "import type { X } from \"undeclared-types\";\nexport type Y = X;\n",
            "tests/helper.ts" => "import { expect } from \"vitest\";\nexport const e = expect;\n",
        ],
        &[],
    ),
];

#[test]
fn script_dependencies_match_cached_and_exact_scans() {
    check_dep15_cases(SCRIPT_CASES);
}

#[test]
fn script_dependency_messages() {
    let repo = repo("dep15-script-messages", SCRIPT_CASES[0].1);
    let findings = run(&repo);
    assert!(findings[0].message.contains("devDependency 'vitest'"));
    assert!(findings[1].message.contains("undeclared package 'axios'"));
    assert!(findings[2].message.contains("undeclared package '@scope/missing'"));
}

#[test]
fn missing_script_manifest_is_ignored() {
    let missing = git_repo(
        "dep15-no-manifest",
        fixtures!["src/index.ts" => "import x from \"anything\";\nexport const y = x;\n"],
    );
    assert!(run(&missing).is_empty());
}
