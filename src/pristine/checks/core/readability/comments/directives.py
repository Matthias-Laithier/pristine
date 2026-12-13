import re

DOC_TEXT_HINT = "allowed only on units a framework or published reference generator reads (STR-4 exceptions)"
COMMENT_REMEDIATION = (
    "do NOT just delete it — first make the code itself carry every piece of intent, invariant, or edge-case detail "
    "(rename identifiers/types, extract named helpers or constants, tighten types, or simplify control flow so the "
    "code is fully self-explanatory), then remove the comment"
)
DOC_REMEDIATION = (
    "do NOT just delete it — preserve all intent, contracts, and edge-case details in clear names, types, and "
    "structure so the code is self-explanatory on its own, then remove the documentation text"
)
SCRIPT_METADATA_MARKER = "# /// "
SCRIPT_METADATA = re.compile(r"(?m)^# /// (?P<type>[a-zA-Z0-9-]+)$\s(?P<content>(^#(| .*)$\s)+)^# ///$")
_NOQA_CODE = r"(?:[A-Z]{1,6}\d+[A-Z0-9]*|ALL)"
DIRECTIVE_COMMENT_PATTERN = re.compile(
    r"^\s*+(?>(?:#+|//+!?|/\*+!?|--+|;+|%+)?)?\s*+(?:"
    rf"noqa(?:\s*:\s*{_NOQA_CODE}(?:\s*,\s*{_NOQA_CODE})*)?\s*$"
    r"|type:\s*(?:ignore(?:\[[A-Za-z0-9_.,\s-]+\])?\s*$|[\w\[\],|\s.]+$)"
    r"|fmt:\s*(off|on|skip)\s*$|pragma:\s*no\s+cover\s*$|(-\*-\s*)?(en)?coding[:=]"
    r"|(pyright|mypy|ty|pyrefly|pylint|ruff|flake8|isort|jshint|jscs)\s*:"
    r"|(eslint|stylelint|oxlint)-(disable|enable)|@ts-(ignore|expect-error|nocheck|check)\b"
    r"|(prettier|biome|deno-lint|dprint)-ignore|(istanbul|c8|v8)\s+ignore\b|<reference\s"
    r"|@(jsx|jsxImportSource|vitest-environment|jest-environment)\b|SPDX-License-Identifier:"
    r")",
    re.IGNORECASE,
)
CHECKED_JAVASCRIPT_SUFFIXES = (".js", ".mjs", ".cjs")
JSDOC_DECORATION = re.compile(r"^\s*(/\*\*|\*/|\*)?|\*/\s*$")
_TYPE, _NAME = r"\{.+\}", r"\[?[\w$.]+(=[^\]]*)?\]?"
TYPE_TAG = re.compile(
    rf"@(type|satisfies)\s*{_TYPE}|@(param|property)\s*{_TYPE}\s*{_NAME}|@returns?\s*{_TYPE}"
    rf"|@typedef\s*({_TYPE}\s*)?[\w$]+|@template\s+({_TYPE}\s+)?[\w$]+(\s*,\s*[\w$]+)*"
)
FRAMEWORK_DECORATOR_NAMES = frozenset(
    {"tool", "tool_plain", "function_tool", "resource", "prompt", "command", "group"}
    | {"get", "post", "put", "patch", "delete", "api_route"}
)
