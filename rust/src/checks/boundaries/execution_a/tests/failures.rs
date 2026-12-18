use super::super::common;
use super::{python, rust, script};
use crate::reports::findings::Severity;
use crate::reports::findings::Severity::{Error, Warning};

type Expected = Option<(usize, Severity)>;
type Case<'a> = (&'a str, &'a str, &'a str, &'a str, Expected);

const LOGGING_HEAD: &str = "import logging\n\nLOG = logging.getLogger(__name__)\nFALLBACK = None\n";
const RUST_FAILURES: &str =
    include_str!("../swallowed_failures/tests/fixtures/rust_empty_error_handlers_and_bare_ok_are_reported_source.txt");

fn python_except(caught: &str, body: &str, tail: &str, head: &str) -> String {
    format!("{head}def load(path):\n    try:\n        read(path)\n    {caught}:\n        {body}\n{tail}")
}

fn assert_first(source: &str, expected: Expected) {
    let found = python("SAFE-4", "load.py", source);
    let actual = found.first().map(|finding| (finding.line, finding.severity));
    assert_eq!(actual, expected, "{source}");
}

fn assert_cases(cases: &[Case<'_>]) {
    for &(caught, body, tail, head, expected) in cases {
        let source = python_except(caught, body, tail, head);
        assert_first(&source, expected);
        assert!(python("SAFE-4", "load.py", &source).len() <= 1, "{source}");
    }
}

#[test]
fn python_silent_and_empty_returns_are_reported() {
    assert_cases(&[
        ("except", "pass", "", "", Some((4, Error))),
        ("except Exception as error", "...", "", "", Some((4, Error))),
        (
            "except (KeyError, BaseException)",
            "return []",
            "",
            "",
            Some((4, Warning)),
        ),
        ("except Exception", "continue", "", "", Some((4, Warning))),
        ("except Exception", "return False", "", "", Some((4, Warning))),
        ("except Exception", "return True", "", "", None),
        ("except Exception", "log(path)\n        raise", "", "", None),
    ]);
}

#[test]
fn python_narrow_silent_handlers_are_classified() {
    assert_cases(&[
        ("except ValueError", "pass", "", "", Some((4, Warning))),
        ("except ValueError", "return None", "", "", None),
        (
            "except (FileNotFoundError, DocumentNotFoundError)",
            "pass",
            "",
            "",
            Some((4, Warning)),
        ),
        (
            "except ValueError",
            "pass",
            "    else:\n        raise Rejected(path)\n",
            "",
            None,
        ),
    ]);
}

#[test]
fn python_assertions_and_narrow_fallbacks_are_exempt() {
    let asserted = python_except("except ValueError", "pass", "", "")
        .replace("read(path)", "read(path)\n        pytest.fail(path)");
    assert!(python("SAFE-4", "load.py", &asserted).is_empty());
    let bare = python_except("except", "pass", "", "").replace("read(path)", "read(path)\n        pytest.fail(path)");
    assert_first(&bare, Some((5, Error)));
    let fallback =
        "def port(text):\n    try:\n        return int(text)\n    except ValueError:\n        pass\n    return 80\n";
    assert!(python("SAFE-4", "port.py", fallback).is_empty());
}

#[test]
fn python_logging_that_returns_a_fallback_is_reported() {
    let printed = python_except("except Exception", "print(path)\n        return None", "", "");
    assert_first(&printed, Some((4, Warning)));
    let logging = python_except(
        "except Exception",
        "logging.exception(path)\n        return None",
        "",
        LOGGING_HEAD,
    );
    assert_first(&logging, Some((8, Warning)));
    let logger = python_except(
        "except Exception",
        "logger.error(path)\n        return None",
        "",
        LOGGING_HEAD,
    );
    assert!(python("SAFE-4", "load.py", &logger).is_empty());
    let constant = python_except(
        "except (KeyError, Exception)",
        "LOG.warning(path)\n        return FALLBACK",
        "",
        LOGGING_HEAD,
    );
    let integer = format!("{LOGGING_HEAD}FALLBACK = 80\n")
        + &python_except("except Exception", "LOG.warning(path)\n        return FALLBACK", "", "");
    assert_first(&constant, Some((8, Warning)));
    assert!(python("SAFE-4", "load.py", &integer).is_empty());
}

#[test]
fn python_unknown_loggers_are_not_logging() {
    let shadowed = python_except(
        "except Exception",
        "logger.error(path)\n        return 0",
        "def report(logger):\n    logger.info(1)\n",
        "from loguru import logger\n",
    );
    assert!(python("SAFE-4", "load.py", &shadowed).is_empty());
    let loguru = python_except(
        "except Exception",
        "logger.error(path)\n        return 0",
        "",
        "from loguru import logger\n",
    );
    assert_first(&loguru, Some((5, Warning)));
    let built_up = python_except(
        "except Exception",
        "self.log.bind(path=path).error(path)\n        return []",
        "",
        "import structlog\n\nself.log = structlog.get_logger()\n",
    );
    assert_first(&built_up, Some((7, Warning)));
}

#[test]
fn rust_empty_error_handlers_are_reported_only_outside_tests() {
    common::assert_lines(&rust("SAFE-4", "src/result.rs", RUST_FAILURES), [3, 4, 8, 10], Warning);
    let tests = "#[cfg(test)]\nmod tests {\n    fn helper() {\n        match result { Err(_) => {} }\n        result.ok();\n    }\n}\n#[test]\nfn result_test() { if let Err(_) = result {} }\n";
    assert!(rust("SAFE-4", "src/result.rs", tests).is_empty());
    assert!(rust("SAFE-4", "tests/result.rs", "fn helper() { result.ok(); }\n").is_empty());
}

fn script_body(body: &str) -> Vec<crate::reports::findings::Finding> {
    let source = format!("try {{ read(path); }} catch (error) {body}\n");
    script("SAFE-4", "load", "ts", &source)
}

#[test]
fn script_catch_bodies_are_classified() {
    let cases = [
        ("{}", Some((1, Warning))),
        ("{ /* best effort */ }", Some((1, Warning))),
        ("{ return null; }", Some((1, Warning))),
        ("{ return {}; }", Some((1, Warning))),
        ("{ return false; }", None),
        ("{ throw new LoadFailed(path, { cause: error }); }", None),
        ("{ console.error(error); return null; }", Some((1, Warning))),
        ("{ logger.warn(error); return null; }", None),
        (
            "{ console.error(error); return Response.json({ error: 'failed' }, { status: 500 }); }",
            None,
        ),
        ("{ console.error(error); throw error; }", None),
    ];
    for (body, expected) in cases {
        let found = script_body(body);
        assert_eq!(
            found.first().map(|finding| (finding.line, finding.severity)),
            expected,
            "{body}"
        );
    }
}

#[test]
fn script_logged_default_constants_resolve_console_and_shadowing() {
    let body = "try { read(path); } catch (error) { console.warn(error); return defaultConfig; }\n";
    for (head, expected) in [
        ("const defaultConfig = {};\n", Some((2, Warning))),
        ("const defaultConfig = { retries: 3 };\n", None),
        ("let defaultConfig = {};\n", None),
        (
            "const defaultConfig = {};\nimport { console } from './terminal';\n",
            None,
        ),
    ] {
        let found = script("SAFE-4", "load", "ts", &format!("{head}{body}"));
        assert_eq!(
            found.first().map(|finding| (finding.line, finding.severity)),
            expected,
            "{head}"
        );
    }
}
