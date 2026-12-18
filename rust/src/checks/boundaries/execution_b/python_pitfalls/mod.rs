mod async_hygiene;
mod closures;
mod footguns;
mod imports;
mod loop_closures;
mod traps;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

const CHECK_ID: &str = "SAFE-40";

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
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

pub fn check_python_pitfalls(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python {
        return Vec::new();
    }
    let bindings = if parsed.text.contains("import") {
        crate::clients::syntax::import_bindings(parsed)
    } else {
        Default::default()
    };
    let mut findings = async_hygiene::cargo_cult_async_findings(parsed);
    findings.extend(async_hygiene::asyncio_call_findings(parsed, &bindings));
    findings.extend(traps::mutable_default_findings(parsed, &bindings));
    findings.extend(traps::class_attribute_findings(parsed, &bindings));
    findings.extend(closures::closure_trap_findings(parsed));
    findings.extend(imports::import_findings(parsed));
    findings.extend(imports::exception_findings(parsed));
    findings.extend(footguns::runtime_footgun_findings(parsed, &bindings));
    findings.sort_by(|left, right| {
        left.line
            .cmp(&right.line)
            .then_with(|| left.message.cmp(&right.message))
    });
    findings
}
