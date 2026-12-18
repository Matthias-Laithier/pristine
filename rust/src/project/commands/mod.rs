pub mod runners;
pub mod shell;
pub use shell::wrappers;
#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::project::commands::runners::{hanging_reason, test_runner_calls};
    use crate::project::commands::shell::{
        command_segments, command_swallows_failure, guarded_program_calls, invoked_make_targets, invoked_script,
        is_operator, positionals, program_calls, with_package_scripts, words_of,
    };
    use crate::project::commands::wrappers::wrapper_child;
    use crate::project::tests_support::args;

    fn scripts() -> BTreeMap<String, String> {
        BTreeMap::from([
            ("test".to_string(), "vitest".to_string()),
            ("check".to_string(), "vitest && eslint .".to_string()),
            ("watch".to_string(), "jest --watchAll".to_string()),
        ])
    }
    #[test]
    fn shlex_matches_python_quoting() {
        assert_eq!(
            words_of("test -z \"$$(prettier --check .)\""),
            args(&["test", "-z", "$$(prettier --check .)"])
        );
        assert_eq!(words_of("a&&b"), args(&["a", "&&", "b"]));
        assert_eq!(words_of("echo 'a b'"), args(&["echo", "a b"]));
        assert_eq!(words_of("a@#comment"), args(&["a@"]));
        assert_eq!(words_of("echo \"unterminated"), args(&["echo", "\"unterminated"]));
        assert_eq!(words_of("a 'b' c"), args(&["a", "b", "c"]));
        assert_eq!(words_of(""), Vec::<String>::new());
    }
    #[test]
    fn swallowed_failures_are_detected() {
        assert!(command_swallows_failure("-ruff check ."));
        assert!(command_swallows_failure("ruff check . || true"));
        assert!(command_swallows_failure("ruff check . || :"));
        assert!(command_swallows_failure("ruff check . || exit 0"));
        assert!(!command_swallows_failure("ruff check . || exit 1"));
        assert!(!command_swallows_failure("ruff check ."));
    }
    #[test]
    fn wrappers_and_guards_expose_children() {
        let calls = program_calls("uv run pristine check .", &["pristine"]);
        assert_eq!(calls, vec![("pristine".to_string(), args(&["check", "."]))]);
        let guarded = guarded_program_calls("test -z \"$$(prettier --check .)\"", &["prettier"]);
        assert_eq!(guarded, vec![("prettier".to_string(), args(&["--check", "."]))]);
        assert!(guarded_program_calls("ruff check .", &["ruff"]).is_empty());
        assert_eq!(
            wrapper_child("uv", &args(&["run", "--project", "app", "mypy", "."])),
            Some(args(&["mypy", "."]))
        );
        assert_eq!(
            wrapper_child("npx", &args(&["--package", "typescript", "tsc", "--noEmit"])),
            Some(args(&["tsc", "--noEmit"]))
        );
        assert_eq!(
            wrapper_child("uvx", &args(&["--from", "pristine-cli", "pristine", "check", "."])),
            Some(args(&["pristine", "check", "."]))
        );
        assert_eq!(wrapper_child("poetry", &args(&["--version"])), None);
    }
    #[test]
    fn make_targets_skip_redirecting_options() {
        assert_eq!(
            invoked_make_targets("@$(MAKE) --no-print-directory check"),
            Vec::<String>::new()
        );
        assert_eq!(invoked_make_targets("make check-all"), args(&["check-all"]));
        assert_eq!(invoked_make_targets("make -C sub check"), Vec::<String>::new());
    }
    #[test]
    fn package_scripts_are_expanded_once() {
        let scripts = BTreeMap::from([
            ("lint".to_string(), "eslint .".to_string()),
            ("verify".to_string(), "npm run lint".to_string()),
            ("format".to_string(), "prettier --check .".to_string()),
        ]);
        let expanded = with_package_scripts(vec!["npm run verify".to_string()], &scripts);
        assert_eq!(expanded, args(&["npm run verify", "eslint .", "npm run lint"]));
        assert_eq!(with_package_scripts(Vec::new(), &scripts), Vec::<String>::new());
    }
    #[test]
    fn scripts_and_positionals_skip_options() {
        let known = scripts();
        assert!(invoked_script("npm", &args(&["run", "test"])).is_some_and(|name| known.contains_key(&name)));
        assert_eq!(invoked_script("npm", &args(&["test"])), Some("test".to_string()));
        assert_eq!(invoked_script("pnpm", &args(&["check"])), Some("check".to_string()));
        assert_eq!(invoked_script("bun", &args(&["--watch", "test"])), None);
        assert_eq!(positionals(&args(&["-x", "run", "--flag", "y"])), args(&["run", "y"]));
        assert!(is_operator("&&"));
        assert!(!is_operator("-x"));
        assert_eq!(
            command_segments("a && b | c"),
            vec![args(&["a"]), args(&["b"]), args(&["c"])]
        );
    }
    #[test]
    fn bare_vitest_hangs() {
        for command in ["vitest", "npx vitest", "pnpm exec vitest", "yarn vitest"] {
            let calls = test_runner_calls(&[command.to_string()], &BTreeMap::new());
            assert_eq!(calls.len(), 1, "{command}");
            assert!(hanging_reason(&calls[0]).is_some(), "{command}");
        }
    }
    #[test]
    fn non_interactive_vitest_passes() {
        for command in [
            "vitest run",
            "npx vitest --run",
            "CI=true vitest",
            "cross-env CI=true vitest",
        ] {
            let calls = test_runner_calls(&[command.to_string()], &BTreeMap::new());
            assert!(calls.iter().all(|call| hanging_reason(call).is_none()), "{command}");
        }
    }
    #[test]
    fn script_forwarded_arguments_are_honoured() {
        let calls = test_runner_calls(&["npm test -- --run".to_string()], &scripts());
        assert!(calls.iter().all(|call| hanging_reason(call).is_none()));
        let calls = test_runner_calls(&["npm run check -- --run".to_string()], &scripts());
        assert!(calls.iter().any(|call| hanging_reason(call).is_some()));
    }
    #[test]
    fn jest_watch_flags_are_detected() {
        for command in ["jest --watch", "jest --watchAll", "npx jest --watchAll=true"] {
            let calls = test_runner_calls(&[command.to_string()], &BTreeMap::new());
            assert!(calls.iter().any(|call| hanging_reason(call).is_some()), "{command}");
        }
        let calls = test_runner_calls(&["jest --watch --watchAll=false".to_string()], &BTreeMap::new());
        assert_eq!(
            hanging_reason(&calls[0]),
            Some(crate::project::commands::runners::JEST_HANG_MESSAGE)
        );
        let calls = test_runner_calls(&["jest --watchAll --watchAll=false".to_string()], &BTreeMap::new());
        assert_eq!(hanging_reason(&calls[0]), None);
    }
}
