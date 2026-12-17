mod async_hygiene;
mod closures;
mod core_traps;
mod imports_and_errors;
mod runtime_footguns;

use super::common::import_bindings;
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

const CHECK_ID: &str = "SAFE-40";

pub fn check_python_pitfalls(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python {
        return Vec::new();
    }
    let bindings = import_bindings(parsed);
    let mut findings = Vec::new();
    findings.extend(async_hygiene::async_hygiene_findings(parsed, &bindings));
    findings.extend(core_traps::core_trap_findings(parsed, &bindings));
    findings.extend(closures::closure_trap_findings(parsed));
    findings.extend(imports_and_errors::imports_and_errors_findings(parsed));
    findings.extend(runtime_footguns::runtime_footgun_findings(parsed, &bindings));
    findings.sort_by(|left, right| {
        left.line
            .cmp(&right.line)
            .then_with(|| left.message.cmp(&right.message))
    });
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Python Async Hygiene, Mutable Defaults, Closures, and Legacy Packages",
    summary: "Python pitfalls: cargo-cult async def without async operations, asyncio.run() inside async def or library modules, deprecated asyncio.get_event_loop(), mutable default arguments and class/dataclass defaults, late-binding closures in loops and comprehensions, inline function imports (exempting optional-import try/except, __getattr__, and TYPE_CHECKING), legacy packages (jose, passlib, pytz, pkg_resources, distutils, async_asgi_testclient), unchained raises inside except blocks, and redundant try/except: raise.",
    languages: CheckLanguages::PythonOnly,
    run: check_python_pitfalls,
};
