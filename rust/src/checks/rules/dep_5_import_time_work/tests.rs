use super::check_import_time_work;
use crate::checks::composition::oop_and_imports::test_support::{lines, parse};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::Language;

fn work(path: &str, source: &str, language: Language) -> Vec<Finding> {
    check_import_time_work(&parse(path, source, language))
}

#[test]
fn reports_python_module_level_work_only() {
    let source = "import logging\nimport os\nimport re\nimport threading\n\nlogger = logging.getLogger(__name__)\nSLUG = re.compile(r\"[a-z]+\")\nAPI_KEY = os.environ[\"PAYMENTS_API_KEY\"]\nTEMPLATE = open(\"invoice.txt\").read()\nprint(\"loading payments\")\n\
        threading.Thread(target=logger.info).start()\n\n\n@app.get(\"/invoices\")\ndef list_invoices():\n    return os.getenv(\"REGION\")\n\n\nclass Settings:\n    region = os.environ.get(\"REGION\")\n\n\nif __name__ == \"__main__\":\n    print(API_KEY)\n";
    let found = work("payments.py", source, Language::Python);
    assert_eq!(
        found
            .iter()
            .map(|finding| (finding.line, finding.severity))
            .collect::<Vec<_>>(),
        [
            (8, Severity::Error),
            (9, Severity::Error),
            (10, Severity::Warning),
            (11, Severity::Error),
            (20, Severity::Error),
        ]
    );
    assert_eq!(
        found[0].message,
        "environment read at import time ('API_KEY = os.environ[\"PAYMENTS_API_KEY\"]'); move it into a function the entrypoint calls"
    );
}

#[test]
fn reports_script_static_work_and_exempts_public_env() {
    let source = "import \"dotenv/config\";\nimport { PrismaClient } from \"@prisma/client\";\n\nexport const apiUrl = process.env.API_URL;\n\
        export const publicUrl = process.env.NEXT_PUBLIC_URL;\nconst prisma = new PrismaClient();\nconsole.log(\"loaded\");\nexport const readKey = () => process.env.API_KEY;\n";
    let found = work("payments.ts", source, Language::TypeScript);
    assert_eq!(
        found
            .iter()
            .map(|finding| (finding.line, finding.severity))
            .collect::<Vec<_>>(),
        [
            (1, Severity::Error),
            (4, Severity::Error),
            (6, Severity::Error),
            (7, Severity::Warning),
        ]
    );
}

#[test]
fn honors_python_definition_evaluation_and_main_guard_else() {
    let source = "@configure(os.getenv('DECORATOR'))\nclass Settings(base(open('base.txt')), metaclass=configure(os.getenv('META'))):\n    class Region:\n        \
        value = os.getenv('REGION')\n    @configure(open('method.txt'))\n    def load(self, region=os.getenv('DEFAULT')):\n        return open('body.txt')\n";
    let found = work("payments.py", source, Language::Python);
    assert_eq!(lines(&found), [1, 2, 4, 5, 6]);

    let source = "import os\nif __name__ == \"__main__\":\n    os.getenv(\"MAIN_ONLY\")\nelse:\n    VALUE = os.getenv(\"ON_IMPORT\")\n";
    let found = work("src/mod.py", source, Language::Python);
    assert_eq!(lines(&found), [5]);
}

#[test]
fn honors_script_static_fields_and_deferred_initializers() {
    let source = "import fs from \"node:fs\";\nclass Settings {\n    static region = fs.readFileSync(\"region\");\n    region = fs.readFileSync(\"later\");\n    \
        static { fs.readFileSync(\"other\"); }\n    method(value = fs.readFileSync(\"default\")) { return value; }\n    [fs.readFileSync(\"key\")]() {}\n}\n";
    let found = work("settings.ts", source, Language::TypeScript);
    assert_eq!(lines(&found), [3, 5, 7]);
}

#[test]
fn exempts_entrypoints_tests_and_destructured_public_env() {
    for path in [
        "__main__.py",
        "conftest.py",
        "migrations/env.py",
        "tests/test_payments.py",
    ] {
        assert!(work(path, "API_KEY = os.environ['PAYMENTS_API_KEY']\n", Language::Python).is_empty());
    }
    assert!(
        work(
            "vite.config.ts",
            "export const apiUrl = process.env.API_URL;\n",
            Language::TypeScript
        )
        .is_empty()
    );
    let source = "const { NODE_ENV } = process.env;\nconst { NODE_ENV: env = 'dev', NEXT_PUBLIC_API } = process.env;\nconst { NODE_ENV: mode, SECRET_KEY } = process.env;\n";
    let found = work("src/env.ts", source, Language::TypeScript);
    assert_eq!(lines(&found), [3]);
}

#[test]
fn reports_asyncio_primitives_but_not_threading_locks() {
    let source = "import asyncio\nimport threading\nfrom asyncio import Condition\nfrom threading import Lock\nLOCK = asyncio.Lock()\nSEM = asyncio.Semaphore(4)\n\
        BSEM = asyncio.BoundedSemaphore(4)\nEVT = asyncio.Event()\nQUEUE = asyncio.Queue()\nCOND = Condition()\nTHREAD_LOCK = threading.Lock()\nPLAIN_LOCK = Lock()\n";
    let found = work("state.py", source, Language::Python);
    assert_eq!(lines(&found), [5, 6, 7, 8, 9, 10]);
}

#[test]
fn reports_eager_generator_iterable_but_skips_lazy_body() {
    let source = "import requests\nITEMS = (x for x in requests.get(\"https://example.com\").json())\n\
        LAZY = (requests.get(\"https://example.com\") for x in range(3))\n\
        NESTED = (y for x in range(3) for y in requests.get(\"https://example.com\").json())\n";
    let found = work("client.py", source, Language::Python);
    assert_eq!(lines(&found), [2]);
}
