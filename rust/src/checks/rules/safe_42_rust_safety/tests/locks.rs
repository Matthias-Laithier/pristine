use super::{lines, rust};

const LOCK_GUARDS: &str = include_str!("fixtures/lock_guards.rs.txt");
const LOCK_CHAINS: &str = include_str!("fixtures/lock_chains.rs.txt");
const LOCK_EXEMPTIONS: &str = include_str!("fixtures/lock_exemptions.rs.txt");
const LOCK_POST_AWAIT: &str = include_str!("fixtures/lock_post_await.rs.txt");

#[test]
fn flags_lock_guards_held_across_await_with_exemptions() {
    assert_eq!(lines(&rust(LOCK_GUARDS)), [2, 5, 6]);
    assert_eq!(lines(&rust(LOCK_CHAINS)), [2, 2]);
    assert!(rust(LOCK_EXEMPTIONS).is_empty());
}

#[test]
fn flags_lock_guards_via_post_await_use_and_implicit_drop() {
    let findings = rust(LOCK_POST_AWAIT);
    assert_eq!(lines(&findings), [2, 9, 16, 21, 27, 36, 46, 52, 59, 66, 74, 82, 90, 98]);
    assert!(findings.iter().all(|finding| finding.message.contains("lock guard")));
}
