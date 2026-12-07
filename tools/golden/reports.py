"""Write minigun-py's rich, quiet and JSON reports, plain and verbose,
for the golden data of minigun-rs's report tests (report.rs
golden_report), into minigun/src/golden/. Usage, from minigun-py's
checkout:

    .venv/bin/python -I path/to/reports.py path/to/minigun/src/golden
"""
import contextlib
import datetime as dt
import io
import sys
from pathlib import Path

from rich.console import Console

import minigun.reporter as reporter_module
from minigun.budget import PropertyPlan
from minigun.cardinality import INFINITE, Cardinality, finite
from minigun.reporter import JSONReporter, QuietReporter, RichReporter
from minigun.search import CounterExample
from minigun.specify import Outcome, Recorded

out_dir = Path(sys.argv[1])


class FixedDatetime(dt.datetime):
    @classmethod
    def now(cls, tz=None):
        return dt.datetime(2026, 12, 7, 13, 12, 0, 5)


reporter_module.datetime = FixedDatetime


def outcome(desc, holds, seconds, **kw):
    base = dict(desc=desc, negated=False, holds=holds, duration=seconds,
                attempts=0, discards=0, counter_example=None, error=None,
                labels={}, coverage={})
    base.update(kw)
    return Outcome(**base)


plans = [
    PropertyPlan("holds", finite(256), 200),
    PropertyPlan("fails 'x'", INFINITE, 10000),
    PropertyPlan("errs", Cardinality(1e7), 50),
]
found = CounterExample({"x": 7, "xs": [1, 2, 3]}, 4)
path = ({"x": 7, "xs": [1, 2, 3]}, {"x": 3, "xs": [1, 2, 3]},
        {"x": 3, "xs": [1, 2]})
holds = outcome("holds", True, 0.0123456, attempts=100, discards=3,
                labels={"even": 50, "odd": 47}, coverage={"even": 0.25})
fails = outcome("fails 'x'", False, 0.5, attempts=5,
                counter_example=CounterExample({"x": 3, "xs": [1, 2]}, 4,
                                               shrinks=2, path=path))
errs = outcome("errs", False, 2.5e-7, attempts=10,
               error='Property "errs" did not reach its coverage',
               stale=(Recorded(5, 3, {"x": "1"}), Recorded(6, 0, {"x": "2"})))
negated = outcome("negated", True, 1.0, negated=True, attempts=7, discards=1,
                  counter_example=CounterExample({"y": 0}, 6, minimal=False,
                                                 path=({"y": 0},)))
replays = outcome("replays", False, 0.25, replayed=2,
                  counter_example=CounterExample({"x": 3}, 8, seed=11,
                                                 path=({"x": 3},)))


def drive(reporter):
    reporter.start_run(["m"], plans)
    reporter.start_module("m")
    for o in (holds, fails, errs, negated, replays):
        reporter.start_property(o.desc)
        if o is fails:
            reporter.found_counter_example(o.desc, found)
        reporter.end_property(o)
        if o is fails:
            reporter.recorded(o.desc, "regressions/m.json")
    reporter.end_module()
    reporter.finish()


def fixed(cls):
    class Fixed(cls):
        @property
        def elapsed(self):
            return 1.23456 if cls is not RichReporter else 4.0
    return Fixed


for verbose, suffix in ((False, ""), (True, "-verbose")):
    rich_out = io.StringIO()
    rich = fixed(RichReporter)(42, 30.0, verbose=verbose)
    rich.console = Console(file=rich_out, width=80, color_system=None,
                           force_terminal=False, legacy_windows=False)
    drive(rich)
    (out_dir / f"report-rich{suffix}.txt").write_text(rich_out.getvalue())
    for cls, name in ((QuietReporter, f"report-quiet{suffix}.txt"),
                      (JSONReporter, f"report{suffix}.json")):
        buffer = io.StringIO()
        with contextlib.redirect_stdout(buffer), \
                contextlib.redirect_stderr(io.StringIO()):
            drive(fixed(cls)(42, 30.0, verbose=verbose))
        (out_dir / name).write_text(buffer.getvalue())
