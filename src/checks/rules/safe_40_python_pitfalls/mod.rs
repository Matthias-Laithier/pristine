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

fn needs_bindings(parsed: &ParsedFile) -> bool {
    let text = &parsed.text;
    if !text.contains("import") {
        return false;
    }
    let asyncio = text.contains("asyncio") && (text.contains("run") || text.contains("get_event_loop"));
    let non_test = !parsed.is_test
        && (text.contains("def")
            || text.contains("lambda")
            || text.contains("class")
            || text.contains("subprocess")
            || text.contains("Popen")
            || text.contains("asyncio"));
    asyncio || non_test
}

fn needs_calls(parsed: &ParsedFile) -> bool {
    let text = &parsed.text;
    let asyncio = text.contains("asyncio") && (text.contains("run") || text.contains("get_event_loop"));
    let subprocess = !parsed.is_test && (text.contains("subprocess") || text.contains("Popen"));
    let sync_primitive = !parsed.is_test
        && text.contains("asyncio")
        && ["Lock", "Semaphore", "Event", "Condition"]
            .iter()
            .any(|name| text.contains(name));
    let alembic = !parsed.is_test && text.contains("add_column") && text.contains("nullable");
    asyncio || subprocess || sync_primitive || alembic
}

pub fn check_python_pitfalls(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python {
        return Vec::new();
    }
    let bindings = if needs_bindings(parsed) {
        crate::clients::syntax::import_bindings(parsed)
    } else {
        Default::default()
    };
    let calls = if needs_calls(parsed) {
        parsed.nodes_of(&["call"])
    } else {
        Vec::new()
    };
    let mut findings = runtime::cargo_cult_async_findings(parsed);
    findings.extend(runtime::asyncio_call_findings(parsed, &bindings, &calls));
    findings.extend(defaults::mutable_default_findings(parsed, &bindings));
    findings.extend(defaults::class_attribute_findings(parsed, &bindings));
    findings.extend(closures::closure_trap_findings(parsed));
    findings.extend(imports::import_findings(parsed));
    findings.extend(exceptions::exception_findings(parsed));
    findings.extend(runtime::runtime_footgun_findings(parsed, &bindings, &calls));
    findings.sort_by(|left, right| {
        left.line
            .cmp(&right.line)
            .then_with(|| left.message.cmp(&right.message))
    });
    findings
}

#[cfg(test)]
mod tests;
