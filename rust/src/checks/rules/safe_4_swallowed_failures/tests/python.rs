use super::super::check_swallowed_failures;
use crate::checks::boundaries::execution_a::common;
use crate::reports::findings::Finding;
use crate::reports::findings::Severity::{self, Error, Warning};

type Expected = Option<(usize, Severity)>;
type Case<'a> = (&'a str, &'a str, &'a str, &'a str, Expected);

const LOGGING_HEAD: &str = "import logging\n\nLOG = logging.getLogger(__name__)\nFALLBACK = None\n";

fn python(path: &str, source: &str) -> Vec<Finding> {
    common::run_python(check_swallowed_failures, path, source)
}

fn python_except(caught: &str, body: &str, tail: &str, head: &str) -> String {
    format!("{head}def load(path):\n    try:\n        read(path)\n    {caught}:\n        {body}\n{tail}")
}

fn assert_first(source: &str, expected: Expected) {
    let found = python("load.py", source);
    let actual = found.first().map(|finding| (finding.line, finding.severity));
    assert_eq!(actual, expected, "{source}");
}

fn assert_cases(cases: &[Case<'_>]) {
    for &(caught, body, tail, head, expected) in cases {
        let source = python_except(caught, body, tail, head);
        assert_first(&source, expected);
        assert!(python("load.py", &source).len() <= 1, "{source}");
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
    assert!(python("load.py", &asserted).is_empty());
    let bare = python_except("except", "pass", "", "").replace("read(path)", "read(path)\n        pytest.fail(path)");
    assert_first(&bare, Some((5, Error)));
    let fallback =
        "def port(text):\n    try:\n        return int(text)\n    except ValueError:\n        pass\n    return 80\n";
    assert!(python("port.py", fallback).is_empty());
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
    assert!(python("load.py", &logger).is_empty());
    let constant = python_except(
        "except (KeyError, Exception)",
        "LOG.warning(path)\n        return FALLBACK",
        "",
        LOGGING_HEAD,
    );
    let integer = format!("{LOGGING_HEAD}FALLBACK = 80\n")
        + &python_except("except Exception", "LOG.warning(path)\n        return FALLBACK", "", "");
    assert_first(&constant, Some((8, Warning)));
    assert!(python("load.py", &integer).is_empty());
}

#[test]
fn python_unknown_loggers_are_not_logging() {
    let shadowed = python_except(
        "except Exception",
        "logger.error(path)\n        return 0",
        "def report(logger):\n    logger.info(1)\n",
        "from loguru import logger\n",
    );
    assert!(python("load.py", &shadowed).is_empty());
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
