use super::CHECK as FILE_CHECK;
use crate::checks::core::test_support::{assert_check, assert_findings, python, rust};

fn statement_lines(count: usize) -> String {
    (0..count).map(|index| format!("value_{index} = {index}\n")).collect()
}

#[test]
fn file_size_limits() {
    for (line_count, expected) in [
        (150usize, vec![]),
        (151, vec![]),
        (200, vec![]),
        (201, vec![(1usize, "error")]),
    ] {
        let findings = (FILE_CHECK.run)(&python(&statement_lines(line_count)));
        assert_findings(&findings, FILE_CHECK.check_id, &expected);
        if line_count == 201 {
            let message = &findings[0].message;
            assert!(message.starts_with("file has 201 lines (hard limit 200);"), "{message}");
            assert!(message.contains("do NOT compress formatting"), "{message}");
        }
    }
}

#[test]
fn file_size_counts_blank_lines_and_the_unterminated_last_line() {
    for ending in ["", "\n"] {
        for (line_count, expected) in [(200usize, vec![]), (201, vec![(1usize, "error")])] {
            let source = format!("{}value = 1{ending}", "\n".repeat(line_count - 1));
            assert_check(&python(&source), &FILE_CHECK, &expected);
        }
    }
}

#[test]
fn rust_file_size_limits() {
    for (line_count, expected) in [(200usize, vec![]), (201, vec![(1usize, "error")])] {
        let source: String = (0..line_count)
            .map(|index| format!("static VALUE_{index}: usize = {index};\n"))
            .collect();
        assert_check(&rust(&source), &FILE_CHECK, &expected);
    }
}
