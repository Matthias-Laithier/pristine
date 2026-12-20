use super::*;
use crate::clients::test_support::python as parse;

#[test]
fn class_attribute_annotations_inject_receiver_paths() {
    let source = "import httpx\nclass Client:\n    session: httpx.Client\n    def run(self) -> None:\n        self.session.get('/x')\n";
    let parsed = parse("a.py", source);
    assert_eq!(python_injected_clients(&parsed), vec![("httpx.Client".to_string(), 3)]);
}

#[test]
fn receiver_store_parameters_inject_class_scope() {
    let source = "import httpx\nclass Client:\n    def __init__(self, client: httpx.Client) -> None:\n        self.client = client\n    def run(self) -> None:\n        self.client.get('/x')\n";
    let parsed = parse("a.py", source);
    let found = python_injected_clients(&parsed);
    assert!(found.contains(&("httpx.Client".to_string(), 3)));
}

#[test]
fn nested_functions_do_not_store_class_attributes() {
    let source = "import httpx\nclass Outer:\n    def __init__(self, c: httpx.AsyncClient) -> None:\n        def nested() -> None:\n            self.c = c\n        class Inner:\n            def run(self) -> None:\n                self.c.get('/inner')\n";
    let parsed = parse("a.py", source);
    assert!(python_injected_clients(&parsed).is_empty());
}

#[test]
fn deep_union_annotations_are_iterative() {
    let depth = 500;
    let union = std::iter::repeat_n("int", depth)
        .chain(std::iter::once("httpx.AsyncClient"))
        .collect::<Vec<_>>()
        .join(" | ");
    let source = format!("import httpx\nasync def f(c: {union}) -> None:\n    await c.get('/x')\n");
    let parsed = parse("a.py", &source);
    assert_eq!(
        python_injected_clients(&parsed),
        vec![("httpx.AsyncClient".to_string(), 2)]
    );
}

#[test]
fn python_fixture_with_optional_union_and_nested_boundaries() {
    let source = concat!(
        "import typing\nfrom typing import Optional, Union\nimport httpx\n",
        "async def a(c: Optional[httpx.AsyncClient]) -> None:\n    await c.get('/a')\n",
        "async def b(c: Union[httpx.AsyncClient, None]) -> None:\n    await c.get('/b')\n",
        "async def c(client: typing.Optional[httpx.AsyncClient]) -> None:\n    await client.get('/c')\n",
        "async def d(client: typing.Union[httpx.AsyncClient, None]) -> None:\n    await client.get('/d')\n",
        "class Outer:\n    def __init__(self, c: httpx.AsyncClient) -> None:\n",
        "        def nested() -> None:\n            self.c = c\n",
        "        class Inner:\n            def run(self) -> None:\n                self.c.get('/inner')\n",
    );
    let parsed = parse("injected.py", source);
    assert_eq!(
        python_injected_clients(&parsed),
        vec![
            ("httpx.AsyncClient".to_string(), 4),
            ("httpx.AsyncClient".to_string(), 6),
            ("httpx.AsyncClient".to_string(), 8),
            ("httpx.AsyncClient".to_string(), 10),
        ]
    );
}

#[test]
fn non_client_annotations_are_ignored() {
    let parsed = parse("a.py", "def f(value: int) -> None:\n    pass\n");
    assert!(python_injected_clients(&parsed).is_empty());
}
