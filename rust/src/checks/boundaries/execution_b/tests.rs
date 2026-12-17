use super::{FILE_CHECKS, python_pitfalls, script_pitfalls, tenacity_bounds};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::files::is_test_path;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

fn run(check: &FileCheck, path: &str, source: &str, language: Language) -> Vec<Finding> {
    let parsed = ParsedFile::parse(path.to_string(), language, source.to_string(), is_test_path(path))
        .expect("source should parse");
    (check.run)(&parsed)
}

fn python(check: &FileCheck, source: &str) -> Vec<Finding> {
    run(check, "app/service.py", source, Language::Python)
}

fn script(check: &FileCheck, source: &str) -> Vec<Finding> {
    run(check, "src/app.ts", source, Language::TypeScript)
}

fn line_severity(findings: &[Finding]) -> Vec<(usize, Severity)> {
    findings
        .iter()
        .map(|finding| (finding.line, finding.severity))
        .collect()
}

#[test]
fn exports_exact_check_metadata() {
    assert_eq!(FILE_CHECKS.len(), 3);
    assert_eq!(
        FILE_CHECKS.iter().map(|check| check.check_id).collect::<Vec<_>>(),
        ["SAFE-23", "SAFE-39", "SAFE-40"]
    );
    assert_eq!(FILE_CHECKS[0].languages, CheckLanguages::PythonOnly);
    assert_eq!(FILE_CHECKS[1].languages, CheckLanguages::ScriptOnly);
    assert_eq!(FILE_CHECKS[2].languages, CheckLanguages::PythonOnly);
    assert_eq!(FILE_CHECKS[0].title, "Bounded Tenacity Retries");
    assert_eq!(
        FILE_CHECKS[1].title,
        "TypeScript & JavaScript Async, Runtime, and Type Hygiene"
    );
    assert_eq!(
        FILE_CHECKS[2].title,
        "Python Async Hygiene, Mutable Defaults, Closures, and Legacy Packages"
    );
}

#[test]
fn safe23_flags_bare_and_missing_retry_policies() {
    let source = r#"from tenacity import retry, retry_if_exception_type, stop_after_attempt, wait_exponential_jitter
@retry
def bare_retry() -> int:
    return 1
@retry(stop=stop_after_attempt(3), retry=retry_if_exception_type(TimeoutError), reraise=True)
def missing_wait() -> int:
    return 2
@retry(wait=wait_exponential_jitter(), retry=retry_if_exception_type(TimeoutError), reraise=True)
def missing_stop() -> int:
    return 3
@retry(stop=stop_after_attempt(3), wait=wait_exponential_jitter(), retry=retry_if_exception_type(TimeoutError))
def missing_reraise() -> int:
    return 4
@retry(stop=stop_after_attempt(3), wait=wait_exponential_jitter(), reraise=True)
def missing_retry_pred() -> int:
    return 5
@retry(stop=stop_after_attempt(3), wait=wait_exponential_jitter(), retry=retry_if_exception_type(TimeoutError), reraise=True)
def bounded() -> int:
    return 6
@retry(stop=stop_after_attempt(3), wait=wait_exponential_jitter(), retry=retry_if_exception_type(TimeoutError), retry_error_callback=lambda s: 0)
def with_callback() -> int:
    return 7
"#;
    let findings = python(&tenacity_bounds::CHECK, source);
    assert_eq!(
        line_severity(&findings),
        [
            (2, Severity::Error),
            (5, Severity::Error),
            (8, Severity::Error),
            (11, Severity::Warning),
            (14, Severity::Warning),
        ]
    );
    assert_eq!(
        findings[0].message,
        "bare '@retry' has no 'stop=' or 'wait=' policy; pass an explicit stop= policy (such as stop_after_attempt(...) or stop_after_delay(...)) and pass an explicit wait= backoff policy (such as wait_exponential_jitter(...))"
    );
    assert!(findings[1].message.contains("has no 'wait=' backoff"));
    assert!(findings[2].message.contains("has no 'stop=' bound"));
    assert_eq!(
        findings[3].message,
        "pass reraise=True so callers receive the real exception instead of RetryError"
    );
    assert!(findings[4].message.contains("pass an explicit retry= predicate"));
}

#[test]
fn safe23_flags_async_retrying_quality_and_edge_policies() {
    let quality = r#"from tenacity import (
    AsyncRetrying,
    Retrying,
    retry,
    retry_if_exception_type,
    stop_after_attempt,
    wait_exponential,
    wait_fixed,
    wait_random,
)

async def bad_sync_retrying() -> None:
    for attempt in Retrying(stop=stop_after_attempt(3), wait=wait_fixed(1), reraise=True):
        with attempt:
            return

@retry(stop=stop_after_attempt(3), wait=wait_exponential(min=1, max=10), retry=retry_if_exception_type(Exception), reraise=True)
def broad_and_jitterless() -> int:
    return 1

@retry(stop=stop_after_attempt(3), wait=wait_exponential(min=1) + wait_random(0, 1), retry=retry_if_exception_type((TimeoutError, BaseException)), reraise=True)
def jittered_but_base_exception() -> int:
    return 2

async def good_async_retrying() -> None:
    async for attempt in AsyncRetrying(stop=stop_after_attempt(3), wait=wait_fixed(1) + wait_random(0, 1), retry=retry_if_exception_type(TimeoutError), reraise=True):
        with attempt:
            return
"#;
    let findings = python(&tenacity_bounds::CHECK, quality);
    assert_eq!(
        line_severity(&findings),
        [
            (13, Severity::Error),
            (13, Severity::Warning),
            (13, Severity::Warning),
            (17, Severity::Error),
            (17, Severity::Warning),
            (21, Severity::Error),
        ]
    );
    assert_eq!(
        findings[0].message,
        "use AsyncRetrying inside async def instead of blocking Retrying"
    );
    assert!(findings[1].message.contains("add jitter"));
    assert!(findings[2].message.contains("retry="));
    assert!(findings[3].message.contains("Exception/BaseException"));

    let edge = r#"from tenacity import retry, retry_if_exception_type, stop_after_attempt, stop_never, wait_exponential_jitter, wait_none
@retry(stop=stop_never, wait=wait_none(), retry=retry_if_exception_type(), retry_error_callback=None)
def bad() -> int:
    return 1
@retry(stop=stop_after_attempt(3), wait=wait_exponential_jitter(), retry=retry_if_exception_type(TimeoutError), retry_error_callback=None, reraise=True)
def ok() -> int:
    return 2
"#;
    let findings = python(&tenacity_bounds::CHECK, edge);
    assert_eq!(
        line_severity(&findings),
        [
            (2, Severity::Error),
            (2, Severity::Error),
            (2, Severity::Error),
            (2, Severity::Warning),
        ]
    );
    assert!(findings[0].message.contains("do not retry bare Exception"));
    assert!(findings[1].message.contains("uses 'stop=stop_never'"));
    assert!(findings[2].message.contains("uses 'wait=wait_none()'"));
}

#[test]
fn safe23_honors_splat_test_and_async_retrying_exemptions() {
    let splat = "from tenacity import retry\n@retry(**kwargs)\ndef run() -> None:\n    pass\n";
    assert!(python(&tenacity_bounds::CHECK, splat).is_empty());

    let missing = "from tenacity.asyncio import AsyncRetrying\nasync def run() -> None:\n    async for attempt in AsyncRetrying():\n        with attempt:\n            return\n";
    let findings = python(&tenacity_bounds::CHECK, missing);
    assert_eq!(
        line_severity(&findings),
        [
            (3, Severity::Error),
            (3, Severity::Error),
            (3, Severity::Warning),
            (3, Severity::Warning),
        ]
    );
    assert!(
        run(
            &tenacity_bounds::CHECK,
            "tests/test_retry.py",
            missing,
            Language::Python,
        )
        .is_empty()
    );
}

#[test]
fn safe39_flags_async_callbacks_and_silent_catches() {
    let source = r#"items.forEach(async (x) => { await work(x); });
items.forEach(async function (x) { await work(x); });
items.forEach((x) => work(x));
new Promise(async (resolve) => { resolve(await work()); });
new Promise(async function (resolve) { resolve(1); });
new Promise((resolve) => { resolve(1); });
void save().catch(() => {});
void save().catch(function () { /* comment only */ });
void save().catch(() => { log(error); });
void readOptional().catch(() => null);
void import('./lazy').catch(() => {});
"#;
    let findings = script(&script_pitfalls::CHECK, source);
    assert_eq!(
        line_severity(&findings),
        [
            (1, Severity::Error),
            (2, Severity::Error),
            (4, Severity::Error),
            (5, Severity::Error),
            (7, Severity::Warning),
            (8, Severity::Warning),
        ]
    );
    assert_eq!(
        findings[0].message,
        "forEach ignores returned promises; use for..of or bounded concurrency"
    );
    assert_eq!(
        findings[2].message,
        "async Promise executor swallows rejections; use an async function directly"
    );
    assert!(findings[4].message.contains("silent .catch()"));
}

#[test]
fn safe39_flags_only_module_stateful_regexes_inside_functions() {
    let source = r#"const GLOBAL_RE = /foo/g;
const STICKY_RE = new RegExp('bar', 'yi');
const SAFE_RE = /baz/i;
const okTop = GLOBAL_RE.test('foo');
function check(s: string) {
  const localRe = /qux/g;
  for (let m = GLOBAL_RE.exec(s); m; m = GLOBAL_RE.exec(s)) { void m; }
  return GLOBAL_RE.test(s) || STICKY_RE.exec(s) || SAFE_RE.test(s) || localRe.test(s);
}
"#;
    let findings = script(&script_pitfalls::CHECK, source);
    assert_eq!(
        line_severity(&findings),
        [(7, Severity::Error), (8, Severity::Error), (8, Severity::Error),]
    );
    assert!(findings.iter().all(|finding| finding.message.contains("matchAll()")));
    assert!(findings[1].message.contains("'GLOBAL_RE'"));
    assert!(findings[2].message.contains("'STICKY_RE'"));
}

#[test]
fn safe39_flags_zero_arg_sort_and_react_mutation_but_not_fresh_copies() {
    let source = r#"export function UserList({ items }: { items: number[] }) {
  const a = items.sort();
  const b = items.sort((x, y) => x - y);
  const c = items.reverse();
  const d = [...items].sort((x, y) => x - y);
  const e = items.slice().reverse();
  const f = Array.from(items).sort((x, y) => x - y);
  const g = Object.keys(items).sort();
  return <div>{a.length + b.length + c.length + d.length + e.length + f.length + g.length}</div>;
}
export function useSorted(items: number[]) {
  return items.reverse();
}
export function plainHelper(items: number[], obj: Record<string, number>) {
  const keys = Object.keys(obj).sort();
  return items.sort((x, y) => x - y).reverse().concat(keys.length);
}
"#;
    let findings = run(&script_pitfalls::CHECK, "src/UserList.tsx", source, Language::Tsx);
    assert_eq!(
        line_severity(&findings),
        [
            (2, Severity::Error),
            (3, Severity::Warning),
            (4, Severity::Warning),
            (12, Severity::Warning),
        ]
    );
    assert!(findings[0].message.contains("pass a comparator"));
    assert!(findings[1].message.contains("React component/hook 'UserList'"));
    assert!(findings[3].message.contains("React component/hook 'useSorted'"));
}

#[test]
fn safe39_flags_accumulator_spread_in_reduce() {
    let source = r#"const a = items.reduce((acc, x) => ({ ...acc, [x]: true }), {});
const b = items.reduce((acc, x) => [...acc, x], []);
const c = items.reduce((acc, x) => {
  return { ...acc, [x]: 1 };
}, {});
const d = items.reduce((acc, x) => {
  acc[x] = 1;
  return acc;
}, {});
"#;
    let findings = script(&script_pitfalls::CHECK, source);
    assert_eq!(
        line_severity(&findings),
        [(1, Severity::Error), (2, Severity::Error), (3, Severity::Error),]
    );
    assert!(findings.iter().all(|finding| finding.message.contains("O(n^2)")));
}

#[test]
fn safe39_flags_runtime_ts_and_unsafe_assertions_with_exemptions() {
    let source = r#"enum Color { Red, Blue }
declare enum AmbientColor { Red }
namespace Legacy { export const x = 1; }
declare namespace AmbientLegacy { export const x: number; }
declare module 'ext' { export const x: number; }
const obj = { a: 1 } as MyType;
const frozen = { a: 1 } as const;
const anyObj = { a: 1 } as any;
const unkObj = { a: 1 } as unknown;
const cssVar = { '--gap': '8px' } as React.CSSProperties;
const cssVarShort = { '--color': 'red', padding: 4 } as CSSProperties;
const plainCss = { color: 'red' } as React.CSSProperties;
const emptyMap = {} as Record<string, string>;
const chained = val as Foo as Bar;
const chainedAngle = <Bar>(<Foo>val);
const viaUnknown = val as unknown as Bar;
const viaAny = val as any as Bar;
"#;
    let findings = script(&script_pitfalls::CHECK, source);
    assert_eq!(
        line_severity(&findings),
        [
            (1, Severity::Warning),
            (3, Severity::Warning),
            (6, Severity::Warning),
            (12, Severity::Warning),
            (14, Severity::Error),
            (15, Severity::Error),
        ]
    );
    assert!(findings[0].message.contains("erasableSyntaxOnly"));
    assert!(findings[2].message.contains("object literal"));
    assert_eq!(
        findings[4].message,
        "chained type assertion bypasses type checking; validate or map explicitly"
    );
}

#[test]
fn safe39_flags_passthrough_catches_and_lost_causes() {
    let source = r#"try { a(); } catch (e) { throw e; }
try { a(); } catch (err) {
  log(err);
  throw new Error('boom');
}
try { a(); } catch (err) {
  throw new TypeError('bad type');
}
try { a(); } catch (err) {
  throw new ApiError('boom', 500);
}
try { a(); } catch (err) {
  throw new Error('boom', { cause: err });
}
try { a(); } catch (err) {
  throw new Error(String(err));
}
"#;
    let findings = script(&script_pitfalls::CHECK, source);
    assert_eq!(
        line_severity(&findings),
        [(1, Severity::Warning), (4, Severity::Warning), (7, Severity::Warning),]
    );
    assert!(findings[0].message.contains("redundant catch clause"));
    assert_eq!(
        findings[1].message,
        "preserve the original error with '{ cause: err }' when wrapping exceptions"
    );
}

#[test]
fn safe39_skips_tests_declarations_and_non_script_languages() {
    let bad = "enum E { A }\nitems.forEach(async (x) => { await work(x); });\n";
    assert!(run(&script_pitfalls::CHECK, "src/types.d.ts", bad, Language::TypeScript,).is_empty());
    assert!(run(&script_pitfalls::CHECK, "src/app.test.ts", bad, Language::TypeScript,).is_empty());
    assert!(python(&script_pitfalls::CHECK, bad).is_empty());
}

#[test]
fn safe40_flags_cargo_cult_async_and_exempts_interfaces() {
    let source = r#"from abc import ABC, abstractmethod
from typing import Protocol, overload, override
async def bad_sync(x: int) -> int:
    return x + 1
async def good_await(coro) -> object:
    return await coro
async def good_gen(items):
    for item in items:
        yield item
async def good_comp(aiter):
    return [x async for x in aiter]
class Repo(Protocol):
    async def fetch(self) -> int: ...
class Base(ABC):
    @abstractmethod
    async def run(self) -> None:
        raise NotImplementedError
class Sub(Base):
    async def handle(self) -> int: return 1
class Impl:
    @override
    async def run(self) -> None: return None
    @overload
    async def parse(self, v: int) -> int: ...
    async def __aenter__(self): return self
    async def sync_method(self) -> int: return 2
@app.exception_handler(ValueError)
async def handle_err(req, exc) -> str: return str(exc)
@app.middleware('http')
async def mw(req, call_next) -> object: return call_next
@workflow.defn
async def run_wf() -> int: return 1
@workflow.run
async def run_entry() -> int: return 2
@router.get('/items')
async def list_items() -> list[int]: return []
"#;
    let findings = python(&python_pitfalls::CHECK, source);
    assert_eq!(
        line_severity(&findings),
        [(3, Severity::Warning), (26, Severity::Warning), (36, Severity::Warning),]
    );
    assert!(findings[0].message.contains("async function 'bad_sync'"));
    assert!(
        run(
            &python_pitfalls::CHECK,
            "tests/test_service.py",
            source,
            Language::Python,
        )
        .is_empty()
    );
}

#[test]
fn safe40_flags_asyncio_run_and_get_event_loop_with_entrypoint_exemptions() {
    let source = r#"import asyncio
async def nested() -> None:
    await asyncio.sleep(0)
    asyncio.run(work())
def lib_entry() -> None:
    asyncio.run(work())
def legacy_loop() -> object:
    return asyncio.get_event_loop()
if __name__ == '__main__':
    asyncio.run(work())
"#;
    let findings = run(&python_pitfalls::CHECK, "app/worker.py", source, Language::Python);
    assert_eq!(
        line_severity(&findings),
        [(4, Severity::Error), (6, Severity::Warning), (8, Severity::Error),]
    );
    assert!(findings[0].message.contains("inside an async function"));
    assert!(findings[1].message.contains("library module"));
    assert!(findings[2].message.contains("get_running_loop"));
    for path in ["app/cli/run.py", "migrations/env.py", "alembic/env.py"] {
        assert_eq!(
            line_severity(&run(&python_pitfalls::CHECK, path, source, Language::Python,)),
            [(4, Severity::Error), (8, Severity::Error)]
        );
    }
    assert_eq!(
        line_severity(&run(
            &python_pitfalls::CHECK,
            "tests/test_worker.py",
            source,
            Language::Python,
        )),
        [(4, Severity::Error)]
    );
}

#[test]
fn safe40_flags_mutable_defaults_and_class_attributes_with_exemptions() {
    let source = r#"from collections import defaultdict, deque
from collections.abc import AbstractSet, Collection, Iterable, Mapping, Sequence
from dataclasses import dataclass, field
from typing import ClassVar, Final
from pydantic import BaseModel
def bad_args(a: list[str] = [], b={}, c=set(), d=defaultdict(int), e=deque()) -> None:
    pass
def good_args(a: list[str] | None = None) -> None:
    pass
@dataclass
class BadDC:
    items: list[str] = []
    ok: list[str] = field(default_factory=list)
    shared: ClassVar[list[str]] = []
class Plain:
    cache: dict[str, int] = {}
    CONST_MAP: dict[str, int] = {}
    allowed: Final[list[str]] = []
    _fields_ = [('x', int)]
    __slots__ = ['a']
    ro_map: Mapping[str, int] = {'a': 1}
    ro_seq: Sequence[str] = ['a']
    ro_col: Collection[str] = ['a']
    ro_set: AbstractSet[str] = {'a'}
    ro_iter: Iterable[str] = ['a']
class Schema(BaseModel):
    tags: list[str] = []
"#;
    let findings = python(&python_pitfalls::CHECK, source);
    assert_eq!(
        line_severity(&findings),
        [
            (6, Severity::Error),
            (6, Severity::Error),
            (6, Severity::Error),
            (6, Severity::Error),
            (6, Severity::Error),
            (12, Severity::Error),
            (16, Severity::Warning),
        ]
    );
    assert!(findings[0].message.contains("parameter 'a'"));
    assert!(findings[5].message.contains("dataclass field 'items'"));
    assert!(findings[6].message.contains("class attribute 'cache'"));
}

#[test]
fn safe40_flags_late_binding_closures_that_escape() {
    let source = r#"def traps(items: list[int], rows: list[dict[str, int]]) -> list[object]:
    fns = [lambda: x for x in items]
    bound = [lambda x=x: x for x in items]
    handlers = {}
    for i in items:
        fns.append(lambda: i)
        handlers[i] = lambda: i
        def inner() -> int:
            return i
        fns.append(inner)
        ok = sorted(rows, key=lambda r: r[i])
    return fns
"#;
    let findings = python(&python_pitfalls::CHECK, source);
    assert_eq!(
        line_severity(&findings),
        [
            (2, Severity::Warning),
            (6, Severity::Warning),
            (7, Severity::Warning),
            (8, Severity::Warning),
        ]
    );
    assert!(findings[0].message.contains("loop variable 'x'"));
    assert!(findings[3].message.contains("closure 'inner'"));
}

#[test]
fn safe40_flags_legacy_and_inline_imports_with_optional_exemptions() {
    let source = r#"from typing import TYPE_CHECKING
import pytz
from jose import jwt
from passlib.context import CryptContext
import pkg_resources
from distutils.version import LooseVersion
from async_asgi_testclient import TestClient
def bad_inline() -> object:
    import json
    return json
def optional_dep() -> object:
    try:
        import uvloop
    except ImportError:
        return None
    return uvloop
def __getattr__(name: str) -> object:
    import os
    return getattr(os, name)
def type_only() -> None:
    if TYPE_CHECKING:
        import pathlib
"#;
    let findings = python(&python_pitfalls::CHECK, source);
    assert_eq!(
        line_severity(&findings),
        [
            (2, Severity::Error),
            (3, Severity::Error),
            (4, Severity::Error),
            (5, Severity::Error),
            (6, Severity::Error),
            (7, Severity::Error),
            (9, Severity::Error),
        ]
    );
    assert!(findings[0].message.contains("imports legacy package 'pytz'"));
    assert!(
        findings[6]
            .message
            .contains("inline import inside function 'bad_inline'")
    );
    assert_eq!(
        run(
            &python_pitfalls::CHECK,
            "tests/test_legacy.py",
            source,
            Language::Python,
        )
        .len(),
        6
    );
}

#[test]
fn safe40_flags_unchained_raises_and_redundant_try_except() {
    let source = r#"def bad_chain() -> None:
    try:
        work()
    except ValueError as err:
        raise RuntimeError('failed')
def good_chains(primary_error: Exception) -> None:
    try:
        work()
    except ValueError as err:
        raise RuntimeError('failed') from err
    try:
        work()
    except ValueError as err:
        log(err)
        raise err
    try:
        cleanup()
    except RuntimeError:
        raise primary_error
def redundant() -> None:
    try:
        work()
    except ValueError:
        raise
"#;
    let findings = python(&python_pitfalls::CHECK, source);
    assert_eq!(
        line_severity(&findings),
        [(5, Severity::Warning), (21, Severity::Warning)]
    );
    assert!(findings[0].message.contains("without chaining"));
    assert!(findings[1].message.contains("redundant try/except"));
}

#[test]
fn safe40_flags_discarded_subprocess_and_undrained_popen_wait() {
    let source = r#"import asyncio
import subprocess

GLOBAL_LOCK = asyncio.Lock()

def run_cmd() -> int:
    subprocess.run(["echo", "hi"])
    proc = subprocess.Popen(["cat"], stdout=subprocess.PIPE)
    proc.wait()
    try:
        return 1
    finally:
        return 2

def upgrade(op, sa) -> None:
    op.add_column("users", sa.Column("role", sa.String(), nullable=False))
"#;
    let findings = run(&python_pitfalls::CHECK, "src/ops.py", source, Language::Python);
    assert_eq!(
        line_severity(&findings),
        [
            (4, Severity::Error),
            (7, Severity::Warning),
            (9, Severity::Error),
            (13, Severity::Error),
            (16, Severity::Warning),
        ]
    );
    assert!(findings[1].message.contains("without check=True"));
    assert!(findings[2].message.contains("can deadlock"));

    let drained = r#"import subprocess
def ok() -> int:
    proc = subprocess.Popen(["cat"], stdout=subprocess.PIPE)
    _ = proc.stdout.read()
    return proc.wait()
"#;
    assert!(run(&python_pitfalls::CHECK, "src/ok.py", drained, Language::Python,).is_empty());
}

#[test]
fn safe40_subprocess_exemptions_and_pipe_owner_scope() {
    let source = r#"import subprocess
def allowed(args, cmd):
    subprocess.run(cmd, check=False)
    subprocess.run(*args)
    result = subprocess.run(cmd)
    return result
def drained():
    proc = subprocess.Popen(["cat"], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    _ = proc.stdout.read()
    _ = proc.stderr.read()
    return proc.wait()
"#;
    assert!(python(&python_pitfalls::CHECK, source).is_empty());
}

#[test]
fn safe40_flags_finally_control_flow_and_all_global_asyncio_primitives() {
    let source = r#"import asyncio
GLOBAL_LOCK = asyncio.Lock()
GLOBAL_SEMAPHORE = asyncio.Semaphore(1)
GLOBAL_BOUNDED = asyncio.BoundedSemaphore(1)
GLOBAL_EVENT = asyncio.Event()
GLOBAL_CONDITION = asyncio.Condition()
def control(items):
    for item in items:
        try:
            work(item)
        finally:
            if item:
                break
            continue
    try:
        work()
    finally:
        def inner():
            return 1
        return 2
async def local():
    await asyncio.sleep(0)
    lock = asyncio.Lock()
    return lock
"#;
    let findings = python(&python_pitfalls::CHECK, source);
    let global: Vec<_> = findings
        .iter()
        .filter(|finding| finding.message.contains("module/class-level"))
        .collect();
    assert_eq!(global.len(), 5);
    assert!(global.iter().all(|finding| finding.severity == Severity::Error));
    assert!(
        findings
            .iter()
            .any(|finding| finding.line == 13 && finding.message.contains("'break' inside a finally"))
    );
    assert!(
        findings
            .iter()
            .any(|finding| finding.line == 14 && finding.message.contains("'continue' inside a finally"))
    );
    assert!(
        findings
            .iter()
            .any(|finding| finding.line == 20 && finding.message.contains("'return' inside a finally"))
    );
    assert!(!findings.iter().any(|finding| finding.line == 18));
}

#[test]
fn safe40_flags_alembic_nullable_without_server_default_only() {
    let source = r#"def upgrade(op, sa):
    op.add_column("users", sa.Column("role", sa.String(), nullable=False))
    op.add_column("users", sa.Column("role", sa.String(), nullable=False, server_default="user"))
    op.add_column("users", sa.Column("role", sa.String(), nullable=True))
    op.add_column(table="users", column=sa.Column("role", sa.String(), nullable=False))
    op.add_column("users", "not-a-column")
"#;
    let findings = python(&python_pitfalls::CHECK, source);
    assert_eq!(
        line_severity(&findings),
        [(2, Severity::Warning), (5, Severity::Warning)]
    );
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("server_default="))
    );
}

#[test]
fn safe40_test_files_keep_only_legacy_import_findings() {
    let source = r#"import pytz
import asyncio
GLOBAL_LOCK = asyncio.Lock()
async def bad():
    return 1
def f(items=[]):
    import json
    try:
        work()
    except ValueError:
        raise RuntimeError('bad')
"#;
    let findings = run(
        &python_pitfalls::CHECK,
        "tests/test_pitfalls.py",
        source,
        Language::Python,
    );
    assert_eq!(line_severity(&findings), [(1, Severity::Error)]);
    assert!(findings[0].message.contains("legacy package 'pytz'"));
}
