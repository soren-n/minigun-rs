"""Write minigun-py's regressions file of fixed entries, the golden file
of minigun-rs's regressions files, into minigun/src/golden/regressions.json.
Run from minigun-py's checkout, with its venv:

    .venv/bin/python -I path/to/regressions.py path/to/minigun/src/golden

The entries match those of the golden test in minigun-rs's
regressions.rs: texts with quotes, backslashes, control and non-ASCII
characters, an empty object, a failure's text and none.
"""

import sys
from pathlib import Path

from minigun.regressions import Regression, _save

ENTRIES = [
    Regression(
        "reversing twice is the identity",
        42,
        7,
        {"xs": "[1, 0]", "flag": "true"},
        {"xs": "[1, 0]", "flag": "true"},
        None,
    ),
    Regression(
        'a "quoted" law \\ with\ttabs',
        18446744073709551615,
        0,
        {"_0": '"line\nbreak é \U0001f600 \x0c\x08"'},
        {},
        "panicked at src/lib.rs:3:5: boom\nsecond line",
    ),
]

_save(Path(sys.argv[1]) / "regressions.json", ENTRIES)
