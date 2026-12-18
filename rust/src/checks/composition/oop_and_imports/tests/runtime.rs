use super::super::import_time_work::check_import_time_work;
use super::super::parameter_mutation::check_parameter_mutation;
use super::support::{lines, parse};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::Language;

fn work(path: &str, source: &str, language: Language) -> Vec<Finding> {
    check_import_time_work(&parse(path, source, language))
}

fn mutation(path: &str, source: &str, language: Language) -> Vec<Finding> {
    check_parameter_mutation(&parse(path, source, language))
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
fn reports_python_item_and_collection_mutations() {
    for source in [
        "def mark_paid(order, paid_at):\n    order['paid_at'] = paid_at\n",
        "def apply_discount(order, cents):\n    order['total'] -= cents\n",
        "def tag(spec, name):\n    spec['tags'][name] = True\n",
        "def drop(order, key):\n    del order[key]\n",
        "def queue(pending: list[str], name: str) -> None:\n    pending.append(name)\n",
        "def queue(pending: dict[str, int] | None, name):\n    pending.pop(name)\n",
    ] {
        let found = mutation("orders.py", source, Language::Python);
        assert_eq!(lines(&found), [2], "{source}");
        assert_eq!(found[0].severity, Severity::Warning);
    }
}

#[test]
fn keeps_rebound_callback_and_unproven_python_mutations() {
    for source in [
        "def mark(order):\n    order = dict(order)\n    order['paid'] = True\n    return order\n",
        "def stamp(headers):\n    headers['at'] = 1\n\n\nsignal.connect(stamp)\n",
        "def queue(pending, name):\n    pending.append(name)\n",
        "def save(session: Session, row):\n    session.add(row)\n",
        "def cache(blocks, slots, values):\n    blocks[slots // 16, :, slots % 16] = values\n",
    ] {
        assert!(mutation("orders.py", source, Language::Python).is_empty(), "{source}");
    }
}

#[test]
fn reports_each_python_parameter_once() {
    let source = "def merge(target, issues: list):\n    target['a'] = 1\n    target['b'] = 2\n    issues.append(3)\n";
    let found = mutation("orders.py", source, Language::Python);
    assert_eq!(lines(&found), [2, 4]);
}

#[test]
fn reports_typed_script_mutations() {
    for source in [
        "export function mark(order: {paid: boolean}) {\n  order.paid = true;\n}",
        "const queue = (items: number[]) => {\n  items.push(1);\n};",
        "function queue(items: Array<number>) {\n  items[0] += 1;\n}",
        "function index(items: Map<string, number>) {\n  items.set('a', 1);\n}",
        "function remove(items: Record<string, number>) {\n  delete items.a;\n}",
        "function clear(items: number[] | null) {\n  items?.pop();\n}",
    ] {
        let found = mutation("orders.ts", source, Language::TypeScript);
        assert_eq!(found.len(), 1, "{source}: {found:?}");
        assert_eq!(found[0].line, 2, "{source}");
    }
}

#[test]
fn keeps_script_callbacks_rebinding_and_shadowed_types() {
    for source in [
        "export function mark(order: {paid: boolean}) {\n  order.paid = true;\n}\nsubscribe(mark);",
        "export function mark(order: {paid: boolean}) {\n  order = {paid: false}; order.paid = true;\n}",
        "function queue(items: ReadonlyArray<number>) { items.push(1); }",
        "type Array<T> = Custom<T>; function queue(items: Array<number>) { items.push(1); }",
        "function queue(items: number[] | Service) { items.push(1); }",
    ] {
        assert!(
            mutation("orders.ts", source, Language::TypeScript).is_empty(),
            "{source}"
        );
    }
}

#[test]
fn builtin_array_reference_does_not_shadow_type() {
    let source = "function queue(items: Array<number>) { items.push(1); } const empty = Array.from([]);";
    assert_eq!(mutation("orders.ts", source, Language::TypeScript).len(), 1);
}
