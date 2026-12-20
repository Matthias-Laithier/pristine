use std::time::Instant;

use super::{raw_script_specifiers, script_external_imports, script_named_at};

fn specs(text: &str) -> Vec<String> {
    raw_script_specifiers(text)
        .into_iter()
        .map(|(specifier, _)| specifier)
        .collect()
}

#[test]
fn malformed_delimiters_stay_linear_and_keep_following_imports() {
    let cases = [
        format!("{}import a from 'after-block';\n", "/* ".repeat(20_000)),
        format!("`{}\nimport a from 'after-btick';\n", "\\`".repeat(20_000)),
        format!("'{}\nimport a from 'after-squote';\n", "\\'".repeat(20_000)),
        format!("\"{}\nimport a from 'after-dquote';\n", "\\\"".repeat(20_000)),
    ];
    let expected = ["after-block", "after-btick", "after-squote", "after-dquote"];
    for (source, want) in cases.iter().zip(expected) {
        let started = Instant::now();
        assert_eq!(specs(source), vec![want.to_string()]);
        assert!(started.elapsed().as_secs_f64() < 0.5, "slow scan on {want}");
    }
}

#[test]
fn unicode_word_chars_match_regex_word_class_parity() {
    assert_eq!(specs("import e\u{0301} from 'combining';\n"), vec!["combining"]);
    assert_eq!(specs("import a\u{200C}b from 'zwnj';\n"), vec!["zwnj"]);
    assert_eq!(specs("import a\u{200D}b from 'zwj';\n"), vec!["zwj"]);
    assert_eq!(specs("import a\u{203F}b from 'connector';\n"), vec!["connector"]);
    assert!(specs("import a\u{00B2} from 'superscript';\n").is_empty());
    assert!(script_external_imports("import { type A\u{0301}, type B\u{203F} } from 'typed';\n", true).is_empty());
}

#[test]
fn script_named_at_backtracks_when_type_is_followed_by_comment() {
    let lines = vec!["import { type /* c */ Foo } from 'pkg';".to_string()];
    assert_eq!(script_named_at(&lines, 1), Some(vec!["type".to_string()]));
    let normal = vec!["import { type Foo, Bar } from 'pkg';".to_string()];
    assert_eq!(
        script_named_at(&normal, 1),
        Some(vec!["Foo".to_string(), "Bar".to_string()])
    );
}

#[test]
fn dollar_from_matches_word_boundary_backtracking() {
    assert_eq!(specs("import $from 'dollar';\n"), vec!["dollar"]);
    assert_eq!(specs("import foo$from 'prefixed';\n"), vec!["prefixed"]);
    assert_eq!(specs("import * as $from 'star';\n"), vec!["star"]);
    assert!(specs("import afrom 'not-boundary';\n").is_empty());
}
