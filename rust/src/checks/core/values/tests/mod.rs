mod model_bindings;
mod model_python;
mod model_script;
mod naive_datetimes;
mod parsing;
mod type_escapes;

use crate::checks::core::values::global_mutation;
use crate::reports::findings::Severity;

use self::parsing::{expect, parsed};

const PYTHON_WRITES: &str = "from collections import defaultdict
PENDING = []
COUNTS = defaultdict(int)
STATUSES = ('paid',)
def queue(invoice):
    PENDING.append(invoice)
    COUNTS[invoice] += 1
    del COUNTS['old']
    STATUSES.count('paid')
def bump():
    global TOTAL
def shadow(PENDING):
    PENDING.append(1)
def rebuild():
    COUNTS = {}
    COUNTS['a'] = 1
";

const PYTHON_OWNED: &str = "import pytest
HANDLERS = {}
HOOKS = []
ROWS = []
RATES = {}
def handles(event_type):
    def register(handler):
        HOOKS.append(handler)
        HANDLERS[event_type] = handler
        return handler
    return register
def rate_for(currency):
    if currency not in RATES:
        RATES[currency] = fetch_rate(currency)
    return RATES[currency]
def load_rates():
    if not RATES:
        RATES.update(fetch_all_rates())
def reset_rates():
    RATES.clear()
@pytest.fixture
def rows():
    ROWS.clear()
ROWS.append(0)
";

const PYTHON_NAMED_LIKE_OWNED: &str = "from metrics import Counter
_PENDING = []
_invoice_cache = {}
SENT = Counter(name='sent')
def register_invoice(invoice):
    _PENDING.append(invoice)
    _invoice_cache[invoice.id] = invoice
    SENT.add(1)
";

const JS_WRITES: &str = "let count = 0;
export const pending: string[] = [];
const index = new Map();
const state = { open: false };
const LIMIT = 3;
export function bump(invoice) {
  count += 1;
  pending.push(invoice);
  index.set(invoice, 1);
  state.open = true;
  pending.map((each) => each);
}
const local = (count) => { count = 2; const pending = []; pending.push(1); };
count = LIMIT;
";

const JS_OWNED: &str = "const formats = new Map();
const listeners = new Set();
let english;
let seen = [];
export function formatFor(locale) {
  const known = formats.get(locale);
  formats.set(locale, known ?? locale);
  english ??= locale;
}
export const subscribe = (listener) => {
  listeners.add(listener);
  return () => listeners.delete(listener);
};
beforeEach(() => { seen = []; });
let highlighter;
export function loadHighlighter() {
  if (highlighter === undefined) { highlighter = createHighlighter(); }
  return highlighter;
}
";

const JS_FLAGS: &str = "let reconnecting = false;
let context = null;
export function reconnect() {
  if (reconnecting) { return; }
  reconnecting = true;
  retry();
  reconnecting = false;
}
export function finishReconnect() {
  reconnecting = false;
}
export function canvasContext() {
  if (context) return context;
  context = createContext();
  return context;
}
";

fn check(path: &str, source: &str, expected: &[usize], context: &str) {
    expect(
        global_mutation::check_global_mutation,
        path,
        source,
        expected,
        Severity::Error,
        context,
    );
}

#[test]
fn global_mutation_reporting_matrix() {
    let cases: &[(&str, &str, &str, &[usize])] = &[
        ("python writes", "invoices.py", PYTHON_WRITES, &[6, 7, 8, 11]),
        ("private names", "invoices.py", PYTHON_NAMED_LIKE_OWNED, &[6, 7]),
        ("script writes", "invoices.ts", JS_WRITES, &[7, 8, 9, 10]),
        ("lazy initialization and resets", "connection.js", JS_FLAGS, &[7, 10]),
        ("script memos, listeners, and hooks", "formats.js", JS_OWNED, &[]),
    ];
    for &(name, path, source, expected) in cases {
        check(path, source, expected, name);
    }
}

#[test]
fn global_mutation_allows_memos_fixtures_and_reports_registrations() {
    let findings = global_mutation::check_global_mutation(&parsed("handlers.py", PYTHON_OWNED));
    assert_eq!(
        findings.iter().map(|finding| finding.line).collect::<Vec<_>>(),
        vec![8, 9]
    );
    assert!(findings.iter().all(|finding| {
        finding
            .message
            .contains("write the registry as a dict literal in its owning module")
    }));
}
