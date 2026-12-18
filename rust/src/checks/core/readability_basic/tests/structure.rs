use super::{Case, assert_cases};
use crate::checks::core::readability_basic::definitions::{COMPONENTS_CHECK, EMPTY_BODIES_CHECK};
use crate::checks::core::readability_basic::nesting;
use crate::syntax::Language;
const THREE_LEVELS: &str = "def ship(orders):\n    for order in orders:\n        if order.paid:\n            with lock(order):\n                send(order)\n";
const TWO_LEVELS: &str =
    "def ship(orders):\n    for order in orders:\n        if order.paid:\n            send(order)\n";
const FOUR_LEVELS: &str = "def ship(orders):\n    for order in orders:\n        if order.paid:\n            with lock(order):\n                while order.pending:\n                    send(order)\n";
const COMPREHENSION_LEVEL: &str = "def ship(batches):\n    for batch in batches:\n        if batch.ready:\n            send([order for order in batch.orders if order.paid])\n";
const NAMED_CALLBACK: &str = "export const useOrders = (orders) => {\n  useEffect(() => {\n    for (const order of orders) {\n      if (order.paid) { send(order); }\n    }\n  });\n};\n";
const TEST_CALLBACKS: &str = concat!(
    "describe(\"invoice\", () => {\n  it.each(cases)(\"sums %s\", (lines) => {\n    for (const line of lines) {\n      if (line.paid) {\n        expect(line).toBeTruthy();\n      }\n    }\n  });\n});\n",
    "register(\"invoice\", () => {\n  for (const line of lines) {\n    if (line.paid) {\n      while (line.pending) { settle(line); }\n    }\n  }\n});\n"
);
const RUST_TWO: &str = "fn ship(orders: &[Order]) {\n    for order in orders {\n        if order.paid {\n            send(order);\n        }\n    }\n}\n";
const RUST_FOUR: &str = "fn ship(orders: &[Order]) {\n    for order in orders {\n        if order.paid {\n            while order.pending {\n                loop {\n                    send(order);\n                }\n            }\n        }\n    }\n}\n";
const RUST_MATCH: &str = "fn route(order: Order) {\n    for line in order.lines {\n        if line.ready {\n            match line.kind {\n                _ => send(line),\n            }\n        }\n    }\n}\n";
const RUST_CLOSURE: &str = "fn ship(orders: &[Order]) {\n    let mut sender;\n    for order in orders {\n        if order.paid {\n            sender = || {\n                send(order);\n            };\n        }\n    }\n}\n";
const RUST_NESTED_FUNCTIONS: &str = concat!(
    "fn outer() {\n    for item in items {\n        if item.ready {\n            send(item);\n        }\n    }\n",
    "    fn inner() {\n        for item in items {\n            if item.ready {\n                while item.pending {\n                    send(item);\n                }\n            }\n        }\n    }\n}\n"
);
const RUST_SCOPES: &str = concat!(
    "fn outer() {\n    for item in items {\n        if item.ready {\n            send(item);\n        }\n    }\n",
    "    mod nested {\n        pub const VALUE: i32 = if true {\n            if true {\n                if true { 1 } else { 0 }\n            } else {\n                0\n            }\n        } else {\n            0\n        };\n    }\n",
    "    impl Inner {\n        const VALUE: i32 = if true {\n            if true {\n                if true { 1 } else { 0 }\n            } else {\n                0\n            }\n        } else {\n            0\n        };\n    }\n}\n"
);
const NESTING_CASES: &[Case] = &[
    ("values.py", Language::Python, TWO_LEVELS, &[]),
    ("values.rs", Language::Rust, RUST_TWO, &[]),
    ("values.py", Language::Python, THREE_LEVELS, &[(4, "warning")]),
    ("values.py", Language::Python, FOUR_LEVELS, &[(5, "error")]),
    ("values.rs", Language::Rust, RUST_FOUR, &[(5, "error")]),
    ("values.py", Language::Python, COMPREHENSION_LEVEL, &[(4, "warning")]),
    (
        "route.js",
        Language::JavaScript,
        "function route(order) {\n  for (const line of order.lines) {\n    if (line.a) { send(line); }\n    else if (line.b) { hold(line); }\n    else if (line.c) { drop(line); }\n  }\n}\n",
        &[],
    ),
    ("use-orders.ts", Language::TypeScript, NAMED_CALLBACK, &[(4, "warning")]),
    (
        "invoice.test.ts",
        Language::TypeScript,
        TEST_CALLBACKS,
        &[(13, "error")],
    ),
    (
        "values.rs",
        Language::Rust,
        "fn ship(orders: &[Order]) {\n    for order in orders {\n        if order.paid {\n            while order.pending {\n                send(order);\n            }\n        }\n    }\n}\n",
        &[(4, "warning")],
    ),
    ("values.rs", Language::Rust, RUST_MATCH, &[(4, "warning")]),
    ("values.rs", Language::Rust, RUST_CLOSURE, &[(5, "warning")]),
    ("values.rs", Language::Rust, RUST_NESTED_FUNCTIONS, &[(10, "warning")]),
    ("values.rs", Language::Rust, RUST_SCOPES, &[]),
    (
        "values.rs",
        Language::Rust,
        "fn route(order: Order) {\n    for line in order.lines {\n        if line.a {\n            send(line);\n        } else if line.b {\n            hold(line);\n        } else if line.c {\n            drop(line);\n        }\n    }\n}\n",
        &[],
    ),
];
const COMPONENT_CASES: &[Case] = &[
    (
        "Parent.tsx",
        Language::Tsx,
        concat!(
            "export function Parent() {\n  function Child() {\n    return <span>inner</span>;\n  }\n  const InlineCard = () => <div>card</div>;\n  const formatLabel = () => 'plain';\n",
            "  return <div><Child /><InlineCard />{formatLabel()}</div>;\n}\nfunction Sibling() {\n  return <span>ok</span>;\n}\nexport const Other = Sibling;\n"
        ),
        &[(2, "error"), (5, "error")],
    ),
    (
        "Outer.tsx",
        Language::Tsx,
        "import { memo, forwardRef } from 'react';\nexport const Outer = memo(forwardRef((_props, _ref) => {\n  const Inner = memo(() => <span>nested</span>);\n  return <div><Inner /></div>;\n}));\n",
        &[(3, "error")],
    ),
    (
        "DefaultOuter.tsx",
        Language::Tsx,
        "import { memo } from 'react';\nexport default memo(() => {\n  const Inner = () => <span>nested</span>;\n  return <div><Inner /></div>;\n});\n",
        &[(3, "error")],
    ),
];
const EMPTY_BODY_CASES: &[Case] = &[
    (
        "values.py",
        Language::Python,
        "class Empty:\n    \"\"\"Doc.\"\"\"\n\ndef empty() -> None:\n    \"\"\"Doc.\"\"\"\n\nclass WithMethod:\n    def run(self) -> None:\n        \"\"\"Doc.\"\"\"\n",
        &[(1, "error"), (4, "error"), (8, "error")],
    ),
    (
        "values.py",
        Language::Python,
        "class Marker:\n    pass\n\ndef marker() -> None:\n    ...\n\nclass Documented:\n    \"\"\"Doc.\"\"\"\n    pass\n\ndef documented() -> None:\n    \"\"\"Doc.\"\"\"\n    ...\n\ndef real() -> int:\n    return 1\n",
        &[],
    ),
    (
        "values.py",
        Language::Python,
        "@mcp.tool()\ndef published() -> None:\n    \"\"\"Doc.\"\"\"\n\ndef outer() -> None:\n    class Inner:\n        \"\"\"Doc.\"\"\"\n    def inner() -> None:\n        \"\"\"Doc.\"\"\"\n",
        &[(2, "error"), (6, "error"), (8, "error")],
    ),
    (
        "values.py",
        Language::Python,
        "def empty() -> None:\n    \"\"\"Doc.\"\"\"\n    # a note\n",
        &[(1, "error")],
    ),
    (
        "values.py",
        Language::Python,
        "class Marker: pass\ndef marker() -> None: ...\n",
        &[],
    ),
    (
        "empty.ts",
        Language::TypeScript,
        "class Empty {}\nfunction empty() {}\n",
        &[],
    ),
];
#[test]
fn nesting_depth_limits() {
    assert_cases(&nesting::CHECK, NESTING_CASES);
}
#[test]
fn flags_nested_react_components() {
    assert_cases(&COMPONENTS_CHECK, COMPONENT_CASES);
}
#[test]
fn flags_docstring_only_bodies_and_allows_intentional_empties() {
    assert_cases(&EMPTY_BODIES_CHECK, EMPTY_BODY_CASES);
}
