use crate::checks::core::values::naive_datetimes;
use crate::reports::findings::Severity;

use super::parsing::expect;

const NAIVE_DATETIMES: &str = "import datetime as dt
from datetime import UTC, date, datetime

datetime.utcnow()
datetime.utcfromtimestamp(created_at)
datetime.now()
datetime.now(tz=None)
datetime.fromtimestamp(created_at)
datetime.today()
dt.datetime.now()
datetime.now(UTC)
datetime.now(tz=UTC)
datetime.fromtimestamp(created_at, UTC)
datetime.fromtimestamp(created_at, tz=UTC)
date.today()
dt.date.today()
datetime.now().astimezone()
(datetime.now() - timedelta(days=1)).date()
int(datetime.fromtimestamp(created_at).timestamp())
datetime.now().strftime(\"%Y%m%d\")
datetime.utcnow().astimezone()
datetime.now().isoformat()


def is_halloween():
    now = datetime.now()
    return now.month == 10 and now.day == 31


def record_order(order):
    placed_at = datetime.now()
    order.placed_at = placed_at
    return placed_at.month
";

#[test]
fn naive_datetimes_reporting_matrix() {
    let cases: &[(&str, &str, &[usize])] = &[
        (
            "instants without a timezone",
            NAIVE_DATETIMES,
            &[4, 5, 6, 7, 8, 9, 10, 21, 22, 31],
        ),
        ("unimported names", "datetime.now()\npendulum.now()\n", &[]),
    ];
    for &(name, source, expected) in cases {
        expect(
            naive_datetimes::run,
            "clock.py",
            source,
            expected,
            Severity::Error,
            name,
        );
    }
}
