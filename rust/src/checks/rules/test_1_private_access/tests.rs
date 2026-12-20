use super::*;
use crate::checks::testing::suite_a::{lines, parse};
use crate::syntax::Language;
const PYTHON_SOURCE: &str = "import os\nimport sys\nfrom collections import namedtuple\n\n\nclass InMemoryLedger:\n    def __init__(self):\n        self._entries = []\n\n    def _record(self, entry):\n        self._entries.append(entry)\n\n\ndef test_charge_stops_after_max_retries(gateway, mocker, monkeypatch):\n    result = retry_charge(gateway, amount_in_cents=4200)\n    assert result._attempt_count == 5\n    result.gateway._session = None\n    assert billing._parse_amount(\"42\") == 42\n    assert result._state._retries == 5\n    \
ledger = InMemoryLedger()\n    ledger._record(\"charge\")\n    assert ledger._entries == [\"charge\"]\n    mocker.patch.object(result._client, \"send\")\n    monkeypatch.setattr(result, \"_client\", None)\n    mock_gateway._calls.clear()\n    fake_clock._now = 0\n    assert Invoice._meta.db_table == \"invoices\"\n    assert result._asdict() == {}\n    assert result.__dict__ == {}\n    assert result.__class__ is Charge\n    frame = sys._getframe()\n    assert result._status_ == \"failed\"\n    os._exit(0)\n";
const SCRIPT_SOURCE: &str = "import { test as check, vi as clock } from \"vitest\";\nfunction helper() { return service._hidden; }\ncheck(\"state\", () => {\n  expect(service._state).toBe(\"ready\");\n  service.client._session = null;\n  expect(service._state._retries).toBe(2);\n  \
fakeStore._state = 1;\n  mock.client._session = null;\n  this._state = 1;\n  expect(Invoice._meta.table).toBe(\"invoice\");\n  clock.spyOn(service._client, \"send\");\n  expect(service.__state__).toBe(1);\n});\n";
#[test]
fn reports_python_private_attribute_access_in_tests() {
    let found = check_private_access_in_tests(&parse("tests/test_billing.py", Language::Python, PYTHON_SOURCE));
    assert_eq!(lines(&found), [16, 17, 18, 19]);
    assert!(found.iter().all(|finding| finding.severity == Severity::Warning));
    assert_eq!(
        found[0].message,
        "test reaches into private attribute 'result._attempt_count'; assert on the public outcome instead: return values, persisted state, emitted events, or calls to fakes"
    );
}
#[test]
fn production_code_and_files_without_tests_are_exempt() {
    assert!(check_private_access_in_tests(&parse("billing/retry.py", Language::Python, PYTHON_SOURCE)).is_empty());
    let load_script = "def send_requests(client):\n    return client._session.post('/charge')\n";
    let conftest = check_private_access_in_tests(&parse("tests/conftest.py", Language::Python, load_script));
    assert_eq!(lines(&conftest), [2]);
    assert!(check_private_access_in_tests(&parse("benchmark/load_test.py", Language::Python, load_script)).is_empty());
}
#[test]
fn reports_script_private_state_in_test_callbacks() {
    for (extension, language) in [("test.ts", Language::TypeScript), ("spec.tsx", Language::Tsx)] {
        let found =
            check_private_access_in_tests(&parse(&format!("tests/orders.{extension}"), language, SCRIPT_SOURCE));
        assert_eq!(lines(&found), [4, 5, 6], "{extension}");
    }
}
#[test]
fn script_access_requires_test_path_and_resolved_callback() {
    let source = "import {test as check} from \"other\";\ncheck(\"state\", () => service._state);\nfunction helper() { return service._state; }\n";
    assert!(check_private_access_in_tests(&parse("tests/orders.test.ts", Language::TypeScript, source)).is_empty());
    assert!(
        check_private_access_in_tests(&parse(
            "orders.ts",
            Language::TypeScript,
            "test(\"state\", () => service._state);"
        ))
        .is_empty()
    );
}
