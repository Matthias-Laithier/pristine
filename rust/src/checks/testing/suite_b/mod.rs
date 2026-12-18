use crate::checks::definitions::{CheckLanguages, FileCheck, PathCheck};

mod mock_discipline;
mod reachability;
mod rtl_craft;
mod rust_attributes;
mod script_scopes;
mod skipped_tests;
#[cfg(test)]
mod test_support;
mod weak_tests;

pub const FILE_CHECKS: &[FileCheck] = &[
    FileCheck {
        check_id: "TEST-6",
        title: "Skipped and Focused Tests",
        summary: "Unconditionally skipped tests (Python @pytest.mark.skip, @pytest.mark.skipif(True/1==1, ...), \
                  @unittest.skipUnless(False, ...), non-strict @pytest.mark.xfail, pytestmark skip/xfail, @unittest.skip, \
                  pytest.skip/self.skipTest including inside 'if True:'; JS/TS *.skip, *.skip.each, *.skipIf(true/1===1), \
                  *.runIf(false), *.todo, xit, xtest, xdescribe) and focused JS/TS tests (*.only, fit, fdescribe).",
        languages: CheckLanguages::All,
        run: skipped_tests::run,
    },
    FileCheck {
        check_id: "TEST-7",
        title: "Assertion-Free and Weak Tests",
        summary: "Python test_* functions and JS/TS/JSX/TSX test/it callbacks with no assertions (error), or whose only \
                  assertions check bare existence or truthiness ('assert x is not None', 'toBeDefined()'), only verify mock \
                  calls ('assert_called*', 'toHaveBeenCalled*'), or are all nested inside conditionals or loops (warning).",
        languages: CheckLanguages::All,
        run: weak_tests::run,
    },
    FileCheck {
        check_id: "TEST-8",
        title: "React Testing Library Craft",
        summary: "React Testing Library anti-patterns in JS/TS/JSX/TSX test files importing @testing-library/: fragile DOM selector/child queries, user/DOM events fired inside waitFor() callbacks, and whole-DOM snapshots on container, baseElement, or asFragment().",
        languages: CheckLanguages::ScriptOnly,
        run: rtl_craft::run,
    },
    FileCheck {
        check_id: "TEST-10",
        title: "Over-Mocking and Unspecced Mocks",
        summary: "Python test modules that construct Mock/MagicMock/AsyncMock without spec=, spec_set=, or wraps=, or call \
                  patch/patch.object without autospec=True, spec=, spec_set=, wraps=, new=, new_callable=, or a positional \
                  replacement. JS/TS/JSX/TSX test files that mock relative or local internal modules with vi.mock, vi.doMock, \
                  jest.mock, or jest.unstable_mockModule.",
        languages: CheckLanguages::All,
        run: mock_discipline::run,
    },
];

pub const PATH_CHECKS: &[PathCheck] = &[PathCheck {
    check_id: "TEST-9",
    title: "Untested Production Modules",
    summary: "Non-test production modules (20+ non-blank lines) in an ecosystem with at least one test file that are not \
              imported directly or transitively by any test. Pure barrels, types.py, schemas.py, .d.ts, paths.py, \
              __main__.py, conftest.py, migrations, stories, and generated files are exempt.",
    run: reachability::run,
}];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_the_five_checks_with_their_language_scope() {
        let ids: Vec<_> = FILE_CHECKS.iter().map(|check| check.check_id).collect();
        assert_eq!(ids, ["TEST-6", "TEST-7", "TEST-8", "TEST-10"]);
        assert_eq!(FILE_CHECKS[0].languages, CheckLanguages::All);
        assert_eq!(FILE_CHECKS[1].languages, CheckLanguages::All);
        assert_eq!(FILE_CHECKS[2].languages, CheckLanguages::ScriptOnly);
        assert_eq!(FILE_CHECKS[3].languages, CheckLanguages::All);
        assert_eq!(PATH_CHECKS.len(), 1);
        assert_eq!(PATH_CHECKS[0].check_id, "TEST-9");
        assert_eq!(PATH_CHECKS[0].title, "Untested Production Modules");
    }
}
