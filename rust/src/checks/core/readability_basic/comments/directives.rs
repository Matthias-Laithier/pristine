use std::sync::LazyLock;

use regex::Regex;

pub const DOC_TEXT_HINT: &str =
    "allowed only on units a framework or published reference generator reads (STR-4 exceptions)";
pub const COMMENT_REMEDIATION: &str = "do NOT just delete it — first make the code itself carry every piece of intent, \
     invariant, or edge-case detail (rename identifiers/types, extract named helpers or constants, tighten types, or \
     simplify control flow so the code is fully self-explanatory), then remove the comment";
pub const DOC_REMEDIATION: &str = "do NOT just delete it — preserve all intent, contracts, and edge-case details in \
     clear names, types, and structure so the code is self-explanatory on its own, then remove the documentation text";
pub const SCRIPT_METADATA_MARKER: &str = "# /// ";

static SCRIPT_METADATA_PATTERN: &str = r"(?m)^# /// (?P<type>[a-zA-Z0-9-]+)$\s(?P<content>(^#(| .*)$\s)+)^# ///$";

pub static SCRIPT_METADATA: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(SCRIPT_METADATA_PATTERN).expect("valid script metadata regex"));

const NOQA_CODE: &str = r"(?:[A-Z]{1,6}\d+[A-Z0-9]*|ALL)";

pub static DIRECTIVE_COMMENT_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    let pattern = format!(
        r"^\s*(?:#+|//+!?|/\*+!?|--+|;+|%+)?\s*(?:noqa(?:\s*:\s*{NOQA_CODE}(?:\s*,\s*{NOQA_CODE})*)?\s*$|type:\s*(?:ignore(?:\[[A-Za-z0-9_.,\s-]+\])?\s*$|[\w\[\],|\s.]+$)|fmt:\s*(off|on|skip)\s*$|pragma:\s*no\s+cover\s*$|(-\*-\s*)?(en)?coding[:=]|(pyright|mypy|ty|pyrefly|pylint|ruff|flake8|isort|jshint|jscs)\s*:|(eslint|stylelint|oxlint)-(disable|enable)|@ts-(ignore|expect-error|nocheck|check)\b|(prettier|biome|deno-lint|dprint)-ignore|(istanbul|c8|v8)\s+ignore\b|<reference\s|@(jsx|jsxImportSource|vitest-environment|jest-environment)\b|SPDX-License-Identifier:)"
    );
    Regex::new(&format!("(?i){pattern}")).expect("valid directive comment regex")
});

pub const CHECKED_JAVASCRIPT_SUFFIXES: &[&str] = &[".js", ".mjs", ".cjs"];

pub static JSDOC_DECORATION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(/\*\*|\*/|\*)?|\*/\s*$").expect("valid jsdoc decoration regex"));

const TYPE: &str = r"\{.+\}";
const NAME: &str = r"\[?[\w$.]+(=[^\]]*)?\]?";

pub static TYPE_TAG: LazyLock<Regex> = LazyLock::new(|| {
    let pattern = format!(
        r"^(?:@(type|satisfies)\s*{TYPE}|@(param|property)\s*{TYPE}\s*{NAME}|@returns?\s*{TYPE}|@typedef\s*({TYPE}\s*)?[\w$]+|@template\s+({TYPE}\s+)?[\w$]+(\s*,\s*[\w$]+)*)$"
    );
    Regex::new(&pattern).expect("valid jsdoc type tag regex")
});

pub const FRAMEWORK_DECORATOR_NAMES: &[&str] = &[
    "tool",
    "tool_plain",
    "function_tool",
    "resource",
    "prompt",
    "command",
    "group",
    "get",
    "post",
    "put",
    "patch",
    "delete",
    "api_route",
];
