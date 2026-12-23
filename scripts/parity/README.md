# Parity with the Python engine

`oracle.py` makes seeded random cases, most of them on or one step beside a limit, asks the live
Python engine for its answers and writes one JSON line a case. The replay
(`crates/engine/tests/replay/mod.rs`) gives the same inputs to the Rust engine and compares every
number to its last bit and every text to its last character.

The large run, with a checkout of the Python project (it is only read) and Python 3.12 or later:

```bash
CROP_STEERING_PY=/path/to/python/project python scripts/parity/oracle.py --seed 1 --cases 20000 --zones 300000 | cargo run --release -p crop-steering-engine --example parity_replay
```

It prints the cases and the mismatches of each function, and fails on any mismatch. Another `--seed`
gives other cases. `--only zone ec_pid` runs some functions only; `runoff` takes most of the time.

One `zone` case is `decide` (phase, threshold, shot, size, reason text, kind, budget exemption),
`next_shot_size`, `waiting_for`, `p1_rise`, `p1_stall`, `p0_stalled`, `floor_share`, `ec_flush_goal`
and `p3_hold_level` on one zone.

`cargo test -p crop-steering-engine` replays a small set that is kept in the repository and needs no
Python. After a change in the Python engine, make it again:

```bash
CROP_STEERING_PY=/path/to/python/project python scripts/parity/oracle.py --fixture crates/engine/tests/fixtures/python_engine.jsonl.gz
```

Where the Rust engine differs on purpose is the list `EXCEPTIONS` in the replay, with the reason for
each; the replay refuses a case marked with any other name.
