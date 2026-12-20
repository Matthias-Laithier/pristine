pub(super) const UNSAFE_BLOCK: &str =
    "`unsafe` block bypasses Rust's safety guarantees; wrap it in a safe, reviewed abstraction";
pub(super) const UNSAFE_FUNCTION: &str =
    "`unsafe fn` widens the unsafe surface; expose a safe API and keep unsafe code in one reviewed abstraction";
pub(super) const UNSAFE_ITEM: &str =
    "`unsafe impl`/`unsafe trait` asserts a contract the compiler cannot check; wrap it safely";
pub(super) const UNSAFE_ALLOW: &str =
    "`#[allow(unsafe_code)]` silences the unsafe ban; remove it and use a safe abstraction";
pub(super) const UNWRAP: &str =
    "`.unwrap()` panics in production; propagate with `?`, match explicitly, or use `unwrap_or`/`unwrap_or_else`";
pub(super) const EXPECT: &str =
    "`.expect()` panics in production; propagate with `?`, match explicitly, or use `unwrap_or`/`unwrap_or_else`";
pub(super) const UNWRAP_ERR: &str =
    "`.unwrap_err()` panics on `Ok` in production; match the `Result` explicitly instead";
pub(super) const EXPECT_ERR: &str =
    "`.expect_err()` panics on `Ok` in production; match the `Result` explicitly instead";
pub(super) const PANIC: &str =
    "`panic!` aborts the task instead of reporting an error; return a `Result` to the caller";
pub(super) const UNREACHABLE: &str =
    "`unreachable!` panics at runtime if the invariant breaks; handle the branch or return an error";
pub(super) const DBG: &str =
    "`dbg!` is a development macro that leaks values and log noise; remove it or use structured logging";
pub(super) const TRANSMUTE: &str =
    "`transmute` reinterprets memory without validation; use a checked conversion (`TryFrom`)";
pub(super) const FORGET: &str = "`mem::forget` leaks resources deterministically; let values drop normally";
pub(super) const INVALID_MEMORY: &str =
    "`mem::zeroed`/`mem::uninitialized` create invalid values; use `Default` or `MaybeUninit`";
pub(super) const LEAK: &str = "`Box::leak` leaks memory for the process lifetime; use a scoped owner or an `Arc`";
pub(super) const UNCHECKED: &str = "`_unchecked` calls bypass bounds or UTF-8 validation; use the checked variant";
pub(super) const STATIC_MUT: &str =
    "`static mut` is unsound under concurrency; use `Atomic*`, `OnceLock`, or a `Mutex`";
pub(super) const PROCESS_EXIT: &str =
    "`std::process::exit`/`abort` kills the whole process from library code; return an error instead";

pub(in super::super) const SUMMARY: &str = concat!(
    "Rust safety and footgun hygiene in production code: unsafe blocks/functions/impls/traits and ",
    "#[allow(unsafe_code)], .unwrap()/.expect()/.unwrap_err()/.expect_err(), panic!/unreachable!/dbg! ",
    "(including panics and unwraps inside known expression macros such as println!/format!/vec!), ",
    "transmute/mem::forget/mem::zeroed/mem::uninitialized/Box::leak and *_unchecked calls, static mut, ",
    "std::process::exit/abort from library code, and sync lock guards held across .await via post-await ",
    "use or high-confidence implicit drop (all error). Test files, #[cfg(test)]/#[test]/#[tokio::test] ",
    "scopes, Cargo benches/, examples/, build.rs and test-utility paths are exempt; main.rs or bin/ paths ",
    "are exempt only for process exits."
);
