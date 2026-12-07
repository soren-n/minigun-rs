"""Write minigun-py's --examples text and JSON for the fixed data of
minigun-rs's report.rs golden_examples, its discovery and draws
stubbed, into minigun/src/golden/. Usage, from minigun-py's checkout:

    .venv/bin/python -I path/to/examples.py path/to/minigun/src/golden
"""
import contextlib
import io
import sys
from pathlib import Path
from types import SimpleNamespace

import minigun.cli as cli
from minigun.orchestrator import OutputMode

out_dir = Path(sys.argv[1])
fixed = {
    "pairs": [{"x": 3, "xs": [1, 2]}, {"x": 0, "xs": []}],
    "no arguments": [{}, {}],
    "quoted \"name\"": [{"s": "café\n"}],
}
props = {"m": ["pairs", "no arguments"], "n": ["quoted \"name\""]}
cli._discover = lambda test_dir, modules, patterns: dict(props)
cli.resolve_all = lambda spec: [
    SimpleNamespace(prop=SimpleNamespace(desc=desc)) for desc in spec
]
cli.first_arguments = lambda resolved, seed, n: fixed[resolved.prop.desc][:n]

for output, name in ((OutputMode.QUIET, "examples.txt"),
                     (OutputMode.JSON, "examples.json")):
    buffer = io.StringIO()
    with contextlib.redirect_stdout(buffer):
        assert cli.show_examples(2, output=output, seed=42)
    (out_dir / name).write_text(buffer.getvalue())
