use super::CHECK;
use crate::checks::core::test_support::{finding_lines, run_rust_check};

#[test]
fn str34_flags_provably_redundant_materializations_and_clones() {
    let source = r#"fn wasteful(items: &[i32], text: &String) -> usize {
    let a = items.iter().copied().collect::<Vec<_>>().into_iter().count();
    let b = items.iter().copied().collect::<Vec<_>>().into_iter().map(|x| x + 1).sum::<i32>() as usize;
    let c = items.iter().collect::<Vec<_>>().len();
    let d = items.to_vec().is_empty() as usize;
    let e = text.clone().len();
    let f = text.to_owned().starts_with("hi") as usize;
    a + b + c + d + e + f
}
"#;
    assert_eq!(finding_lines(&run_rust_check(&CHECK, source)), [2, 3, 4, 5, 6, 7]);
}

#[test]
fn str34_exempts_ownership_escaping_double_ended_and_exact_size_iters() {
    let source = r#"fn valid(items: &[i32], text: &String) -> impl Iterator<Item = i32> {
    let _ = items.iter().copied().collect::<HashSet<_>>().len();
    let _ = items.iter().copied().collect::<Vec<_>>().into_iter().rev().count();
    let _ = items.iter().copied().collect::<Vec<_>>().into_iter().map(|x| x + 1).rev().count();
    let _ = items.iter().copied().collect::<Vec<_>>().into_iter().next_back();
    let _ = items.iter().copied().collect::<Vec<_>>().into_iter().len();
    let _ = items.to_vec().into_iter().count();
    let owned = text.clone();
    let _ = owned.len();
    items.iter().copied().collect::<Vec<_>>().into_iter().map(|x| x + 1)
}
"#;
    assert!(run_rust_check(&CHECK, source).is_empty());
}
