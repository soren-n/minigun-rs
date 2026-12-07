"""Write minigun-py's text of a fixed program and of its two mismatches,
the golden file of minigun-rs's stateful module, into
minigun/src/golden/stateful.txt. Run from minigun-py's checkout, with its
venv:

    .venv/bin/python -I path/to/stateful.py path/to/minigun/src/golden

The machine is a counter whose model and arguments are integers, so the
texts are the same in both languages: a step without arguments, with one
and with a pair, a program, a postcondition's mismatch and a
precondition's. The machine and programs match those of the golden test
in minigun-rs's stateful.rs.
"""

import sys
from pathlib import Path

import minigun.generate as g
import minigun.stateful as st


class Counter:
    """A counter whose move forgets its second amount."""

    def __init__(self) -> None:
        self.value = 0

    def add(self, n: int) -> None:
        self.value += n

    def move(self, a: int, b: int) -> None:
        self.value += a

    def sub(self, n: int) -> None:
        self.value -= n


add = st.command(
    "add",
    lambda counter, n: counter.add(n),
    arguments=g.int_range(0, 9),
    next_state=lambda total, n: total + n,
)
move = st.command(
    "move",
    lambda counter, args: counter.move(*args),
    arguments=g.tuples(g.int_range(0, 9), g.int_range(0, 9)),
    next_state=lambda total, args: total + args[0] + args[1],
)
sub = st.command(
    "sub",
    lambda counter, n: counter.sub(n),
    arguments=g.int_range(0, 9),
    precondition=lambda total, n: total >= n,
    next_state=lambda total, n: total - n,
)
total = st.command(
    "total",
    lambda counter, _: counter.value,
    postcondition=lambda total, _, result: result == total,
)
counter = st.machine(0, add, move, sub, total)


def mismatch(program: st.Program[int, Counter]) -> str:
    try:
        program.run(Counter())
    except st.ModelMismatch as error:
        return str(error)
    raise AssertionError("the program matched its model")


rejected = st.Program(
    counter, (st.Step(add, 3), st.Step(move, (1, 2)), st.Step(total, None))
)
unmet = st.Program(counter, (st.Step(add, 1), st.Step(sub, 5)))
lines = [repr(rejected), mismatch(rejected), repr(unmet), mismatch(unmet)]
(Path(sys.argv[1]) / "stateful.txt").write_text("\n".join(lines) + "\n")
