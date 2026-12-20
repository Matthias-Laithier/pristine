mod closures;
mod defaults;
mod exceptions;
mod imports;
mod loop_closures;
mod runtime;

use crate::checks::boundaries::execution_b::common;
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

const CHECK_ID: &str = "SAFE-40";

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Python Async Hygiene, Mutable Defaults, Closures, and Legacy Packages",
    summary: concat!(
        "Python pitfalls: cargo-cult async def without async operations, asyncio.run() inside async def or library ",
        "modules, deprecated asyncio.get_event_loop(), mutable default arguments and class/dataclass defaults, ",
        "late-binding closures in loops and comprehensions, inline function imports (exempting optional-import try/except, ",
        "__getattr__, and TYPE_CHECKING), legacy packages (jose, passlib, pytz, pkg_resources, distutils, ",
        "async_asgi_testclient), unchained raises inside except blocks, and redundant try/except: raise."
    ),
    languages: CheckLanguages::PythonOnly,
    run: check_python_pitfalls,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

pub fn check_python_pitfalls(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python {
        return Vec::new();
    }
    let bindings = if parsed.text.contains("import") {
        crate::clients::syntax::import_bindings(parsed)
    } else {
        Default::default()
    };
    let mut findings = runtime::cargo_cult_async_findings(parsed);
    findings.extend(runtime::asyncio_call_findings(parsed, &bindings));
    findings.extend(defaults::mutable_default_findings(parsed, &bindings));
    findings.extend(defaults::class_attribute_findings(parsed, &bindings));
    findings.extend(closures::closure_trap_findings(parsed));
    findings.extend(imports::import_findings(parsed));
    findings.extend(exceptions::exception_findings(parsed));
    findings.extend(runtime::runtime_footgun_findings(parsed, &bindings));
    findings.sort_by(|left, right| {
        left.line
            .cmp(&right.line)
            .then_with(|| left.message.cmp(&right.message))
    });
    findings
}

#[cfg(test)]
mod tests;
