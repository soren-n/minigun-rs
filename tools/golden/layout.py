"""Write pprint's layout of random values at width 72, the golden file of
minigun-rs's layout of long values, into minigun/src/golden/layout.txt.
It needs only the standard library; run beside the other golden
scripts, from minigun-py's checkout:

    .venv/bin/python -I path/to/layout.py path/to/minigun/src/golden

The values are ints, bools, strings of letters, lists, tuples and dicts,
whose repr reads as Rust's Debug text once single quotes become double
and bools are lowercased (same lengths). A case whose layout splits a
string, which minigun-rs does not do, would be left out (strings of
letters this short are not split). Each case is the one-line text,
then its layout, then a line `---`.
"""

import pprint
import random
import string
import sys
from pathlib import Path
from typing import Any

rng = random.Random(72)


def value(depth: int) -> Any:
    containers = depth < 4
    kind = rng.choice(
        ["int", "str", "bool"]
        + (["list", "list", "tuple", "dict"] * 2 if containers else [])
    )
    if kind == "int":
        return rng.choice(
            [rng.randint(0, 9), rng.randint(-1000, 1000), rng.randint(0, 10**12)]
        )
    if kind == "str":
        size = rng.randint(0, 8)
        return "".join(rng.choice(string.ascii_letters) for _ in range(size))
    if kind == "bool":
        return rng.random() < 0.5
    if kind == "list":
        return [value(depth + 1) for _ in range(rng.randint(0, 6))]
    if kind == "tuple":
        return tuple(value(depth + 1) for _ in range(rng.randint(0, 4)))
    keys = [
        rng.randint(0, 99) if rng.random() < 0.5 else value(4)
        for _ in range(rng.randint(0, 5))
    ]
    return {key: value(depth + 1) for key in keys if not isinstance(key, bool)}


def rust(text: str) -> str:
    return (
        text.replace("'", '"').replace("True", "true").replace("False", "false")
    )


def rejoined(laid: str) -> str:
    lines = laid.split("\n")
    return " ".join([lines[0]] + [line.lstrip(" ") for line in lines[1:]])


cases: list[str] = []
while len(cases) < 150:
    item = [value(1) for _ in range(rng.randint(1, 3))]
    flat = repr(item)
    laid = pprint.pformat(item, width=72, sort_dicts=False)
    if rejoined(laid) != flat:
        continue  # pprint split a string
    cases.append(f"{rust(flat)}\n{rust(laid)}\n---\n")
(Path(sys.argv[1]) / "layout.txt").write_text("".join(cases))
