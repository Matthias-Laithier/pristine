use crate::checks::core::placement::common::test_support::parse;
use crate::reports::findings::Severity;
use crate::syntax::Language;

use super::check::check_global_placement;

const RUST_CASES: &[(&str, &[usize])] = &[
    (
        "use std::time::Duration;\nconst RETRY_COUNT: u32 = 3;\npub struct Client;\nimpl Client {\n    const NESTED: u32 = 1;\n}\nfn connect() {}\nstatic DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);\nconst LATE: u32 = 4;\nenum Mode { Fast }\nstatic AFTER_ENUM: &str = \"x\";\n",
        &[8, 9, 11],
    ),
    ("const LIMIT: u32 = 3;\nfn run() {}\nstatic NAME: &str = \"x\";\n", &[3]),
    (
        "fn run() {}\n#[cfg(test)]\nconst TEST_LIMIT: u32 = 3;\n#[cfg(test)]\nfn helper() {}\n#[cfg(all(test, unix))]\nstatic TEST_NAME: &str = \"x\";\nconst PROD_LIMIT: u32 = 4;\n",
        &[8],
    ),
    ("#![cfg(test)]\nfn run() {}\nconst LATE: u32 = 3;\n", &[]),
    (
        "fn run() {\n    const LOCAL: u32 = 3;\n}\nstruct Handler;\nfn other() {\n    static LOCAL: u32 = 3;\n}\n",
        &[],
    ),
];

const PY_FLAG: &str = "import os\n\nRETRY_COUNT = 3\n\n\ndef send(invoice):\n    return invoice\n\n\nSMTP_PORT = 587\n";
const TS_FLAG: &str = "const RETRY_COUNT = 3;\nexport const sendInvoice = (invoice) => invoice;\nconst DEFAULT_INVOICE = sendInvoice({});\nexport const SMTP_PORT = 587;\n";
const DEPENDENT: &str = "def send():\n    pass\ndef cancel():\n    pass\nHANDLERS = (send, cancel)\nDEFAULT = HANDLERS[0]\ndef unrelated():\n    pass\nLATE = build_registry(send)\n";
const INTERRUPTED: &str =
    "def send():\n    pass\ndef unrelated():\n    pass\ndef cancel():\n    pass\nHANDLERS = (send, cancel)\n";
const CAPWORDS: &str = "from metrics import Counter\n\n\ndef send(invoice):\n    return invoice\n\n\nDefaultCurrency = 'EUR'\nSentInvoices = Counter('sent')\nPermissions = READ | WRITE\n";
const TS_CAPWORDS: &str =
    "export function send(invoice) {\n  return invoice;\n}\nexport const InvoiceStatus = { paid: 'paid' };\n";
const TYPES: &str = concat!(
    "from typing import TypeAlias, Literal, TypeVar\nimport typing as t\nfrom pydantic import create_model\n\n\n",
    "class Handler:\n    pass\n\n\n__version__ = '1.0'\nInvoiceId: TypeAlias = str\n",
    "Status = Literal['paid', 'open']\nInvoiceT = TypeVar('InvoiceT')\nMaybeId = int | None\n",
    "Lines = t.Sequence[str]\nAmount = float\nRefund = create_model('Refund', amount=(float, ...))\n",
);
const REGISTRATIONS: &str = concat!(
    "class Pattern:\n    pass\nclass Rule:\n    pattern: Pattern\nFIRST = Pattern('first')\nSECOND = Pattern('second')\n",
    "RULES = (Rule(FIRST), Rule(SECOND))\ndef first():\n    return helper()\ndef helper():\n    return 0\n",
    "def second():\n    return first()\nCHECKS = (first, second)\n",
);
const CALLBACK: &str =
    "def send(invoice):\n    return invoice\ndef callback(send=send):\n    return send(1)\nHANDLERS = (send,)\n";
const MAIN_GUARD: &str = "from typing import TypeAlias\n\n\nclass Handler:\n    pass\n\n\nHANDLERS = build_registry(Handler)\nDEFAULT_HANDLER = HANDLERS['default']\n__version__ = '1.0'\nInvoiceId: TypeAlias = str\nPayload = dict[str, str]\n\nif __name__ == '__main__':\n    exit_code = 0\n";
const TS_RELATED: &str = "function send(invoice) { return invoice; }\nfunction send_reminder(invoice) { return send(invoice); }\nconst HANDLERS = {send, send_reminder};\n";

const FLAG_CASES: &[(&str, &str, Language, &[usize])] = &[
    ("billing.py", PY_FLAG, Language::Python, &[10]),
    ("billing.ts", TS_FLAG, Language::TypeScript, &[4]),
    ("billing.py", DEPENDENT, Language::Python, &[9]),
    ("billing.py", INTERRUPTED, Language::Python, &[7]),
    ("billing.py", CAPWORDS, Language::Python, &[8, 9, 10]),
    ("billing.ts", TS_CAPWORDS, Language::TypeScript, &[4]),
];
const EXEMPT_CASES: &[(&str, &str, Language)] = &[
    ("billing.py", TYPES, Language::Python),
    ("billing.py", REGISTRATIONS, Language::Python),
    ("billing.py", CALLBACK, Language::Python),
    ("billing.py", MAIN_GUARD, Language::Python),
    ("handlers.ts", TS_RELATED, Language::TypeScript),
];
const SCOPE_CASES: &[(&str, Option<usize>)] = &[
    ("def unrelated(send):\n    return send\n", Some(5)),
    ("def unrelated():\n    send = 1\n    return send\n", Some(6)),
    ("def unrelated():\n    for send in (1,):\n        pass\n", Some(6)),
    (
        "def unrelated():\n    from billing import send\n    return send\n",
        Some(6),
    ),
    (
        "def unrelated():\n    def send():\n        return 1\n    return send\n",
        Some(7),
    ),
    ("def unrelated():\n    return invoice.send\n", Some(5)),
    ("def callback():\n    return send(1)\n", None),
    ("def callback(send=send):\n    return send(1)\n", None),
    (
        "class Callback:\n    send = None\n    def execute(self):\n        return send(1)\n",
        None,
    ),
    (
        "def callback():\n    def nested():\n        from billing import send\n        return send(1)\n    return send(1)\n",
        None,
    ),
    ("def unrelated():\n    return [send for send in (1,)]\n", Some(5)),
];

fn lines(path: &str, source: &str, language: Language) -> Vec<usize> {
    check_global_placement(&parse(path, source, language))
        .iter()
        .map(|finding| finding.line)
        .collect()
}

#[test]
fn rust_constants_follow_definition_and_test_scope() {
    for (source, expected) in RUST_CASES {
        let findings = check_global_placement(&parse("src/client.rs", source, Language::Rust));
        assert_eq!(
            findings.iter().map(|finding| finding.line).collect::<Vec<_>>(),
            *expected,
            "{source}"
        );
        assert!(findings.iter().all(|finding| finding.severity == Severity::Warning));
    }
}

#[test]
fn flags_only_misplaced_globals() {
    for (path, source, language, expected) in FLAG_CASES {
        assert_eq!(lines(path, source, *language), *expected, "{source}");
    }
}

#[test]
fn exempts_types_dependencies_and_related_registries() {
    for (path, source, language) in EXEMPT_CASES {
        assert!(lines(path, source, *language).is_empty(), "{source}");
    }
}

#[test]
fn python_reference_scopes_match_python() {
    for (declaration, expected) in SCOPE_CASES {
        let source = format!("def send(invoice):\n    return invoice\n{declaration}HANDLERS = (send,)\n");
        let expected: Vec<usize> = expected.iter().copied().collect();
        assert_eq!(
            lines("billing.py", &source, Language::Python),
            expected,
            "{declaration}"
        );
    }
}

#[test]
fn script_scopes_shadow_module_dependencies() {
    for body in ["return send;", "const send = 1; return send;"] {
        let source = format!(
            "function send(invoice) {{ return invoice; }}\nfunction unrelated(send) {{ {body} }}\nconst HANDLERS = {{send}};\n"
        );
        assert_eq!(lines("handlers.ts", &source, Language::TypeScript), [3], "{body}");
    }
}
