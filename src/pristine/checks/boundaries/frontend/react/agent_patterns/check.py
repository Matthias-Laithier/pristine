from pristine.checks.boundaries.frontend import jsx_nodes as jn
from pristine.checks.boundaries.frontend.react.agent_patterns.nextjs import nextjs_findings
from pristine.checks.boundaries.frontend.react.agent_patterns.nextjs_traps import nextjs_trap_findings
from pristine.checks.boundaries.frontend.react.agent_patterns.react_slop import react_slop_findings
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding
from pristine.syntax import parsing as sp

CHECK_ID = "SAFE-41"


def check_agent_patterns(parsed: sp.ParsedFile) -> list[Finding]:
    if not jn.is_eligible(parsed, jn.SCRIPT_LANGUAGES_SET, skip_tests=True):
        return []
    findings = [
        *react_slop_findings(parsed, CHECK_ID),
        *nextjs_findings(parsed, CHECK_ID),
        *nextjs_trap_findings(parsed, CHECK_ID),
    ]
    return sorted(findings, key=lambda finding: finding.line) if len(findings) > 1 else findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="React, Next.js, and Frontend Agent Patterns",
    summary=(
        "Frontend agent anti-patterns in JS/TS/JSX/TSX: manual loading/pending useState(false) duplicating "
        "useMutation.isPending or useQuery.isPending/isFetching, JSX element maps built and dynamically indexed "
        "inside component render bodies, imperative DOM queries or innerHTML writes inside React components, "
        "'use client' on Next.js App Router page/layout files, server-only module imports in 'use client' files, "
        "and unvalidated 'use server' Server Actions mutating state without schema parsing. Tests and .d.ts are exempt."
    ),
    run=check_agent_patterns,
)
