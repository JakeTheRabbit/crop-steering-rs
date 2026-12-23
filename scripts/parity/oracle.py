"""Seeded random cases and what the reference Python engine answers, as JSONL on stdout.

    CROP_STEERING_PY=<checkout of the Python project> python oracle.py --seed 1 --cases 20000 [--zones N]

Reads the reference and never writes to it. `crates/engine/tests/replay` reads the lines; see README.md.
A case marked "x" is one where the Rust engine differs on purpose: its "o" is then the safe answer the
Rust engine must give, and the replay's EXCEPTIONS says why.
"""

import sys

sys.dont_write_bytecode = True

import argparse  # noqa: E402
import ast  # noqa: E402
import dataclasses  # noqa: E402
import gzip  # noqa: E402
import importlib.util  # noqa: E402
import io  # noqa: E402
import json  # noqa: E402
import math  # noqa: E402
import os  # noqa: E402
import random  # noqa: E402
import re  # noqa: E402
import types  # noqa: E402
from collections import Counter, defaultdict  # noqa: E402
from datetime import date, datetime, timedelta, timezone  # noqa: E402
from pathlib import Path  # noqa: E402
from zoneinfo import ZoneInfo  # noqa: E402

ROOT = Path(os.environ.get("CROP_STEERING_PY") or sys.exit("set CROP_STEERING_PY to the Python project"))
sys.path.insert(0, str(ROOT / "crop-steering-engine" / "src"))

from crop_steering_engine import core, defaults, flow, guards, shot_length, timers  # noqa: E402

INTEGRATION = ROOT / "custom_components" / "crop_steering"
ADDON = ROOT / "addons" / "f2_control" / "f2_control"


def load(path, name, package=None):
    if package:
        pkg = types.ModuleType(package)
        pkg.__path__ = [str(path.parent)]
        sys.modules.setdefault(package, pkg)
        name = f"{package}.{name}"
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod


def functions(path, names, env):
    """The named functions or methods of a module that cannot be imported here, compiled from its source as they stand."""
    tree = ast.parse(path.read_text(encoding="utf-8"))
    found = {n.name: n for n in ast.walk(tree) if isinstance(n, ast.FunctionDef) and n.name in names}
    missing = set(names) - set(found)
    if missing:
        sys.exit(f"{path.name} no longer has {sorted(missing)}: the reference moved, so read it again")
    exec(compile(ast.Module([found[n] for n in names], []), str(path), "exec"), env)
    return types.SimpleNamespace(**{n: env[n] for n in names})


runoff = load(ADDON / "runoff_balance.py", "runoff_balance")
const = load(INTEGRATION / "const.py", "const", "reference")
calculations = load(INTEGRATION / "calculations.py", "calculations", "reference")


class Clock(datetime):
    """The reference's `datetime.now()`, at a time the case chooses."""

    at = None

    @classmethod
    def now(cls, tz=None):
        return cls.at


live = functions(
    ADDON / "controller.py",
    ["usable_lights", "_lights_on", "_hours_to", "_grow_day_start", "_new_grow_day", "_read_sensor", "_unreadable"],
    {
        "timedelta": timedelta,
        "timezone": timezone,
        "datetime": Clock,
        "UNITS": defaults.UNITS,
        "SENSOR_MAX_AGE_MIN": 20.0,
    },
)
bounds = functions(
    INTEGRATION / "bounds.py",
    ["_positive", "daily_volume_bound", "starting_daily_volume", "shot_duration_bound"],
    {
        "math": math,
        "ENTITY_DEFAULTS": defaults.ENTITY_DEFAULTS,
        "ZONE_BOUNDS": defaults.ZONE_BOUNDS,
        "ZONE_STARTS": defaults.ZONE_STARTS,
    },
)

NAN, INF = math.nan, math.inf
seen = Counter()


def enc(v):
    if isinstance(v, float) and not math.isfinite(v):
        return "nan" if v != v else ("inf" if v > 0 else "-inf")
    if isinstance(v, dict):
        return {k: enc(x) for k, x in v.items()}
    if isinstance(v, (list, tuple)):
        return [enc(x) for x in v]
    return v


def line(**case):
    print(json.dumps(enc(case), ensure_ascii=False, separators=(",", ":")))


# ---------------------------------------------------------------- numbers on and around the edges
def near(r, *values):
    """One of the values: itself, one ulp either side, a rounding step off, or a little way off."""
    v = float(r.choice(values))
    if not math.isfinite(v):
        return v
    k = r.random()
    if k < 0.30:
        return v
    if k < 0.45:
        return math.nextafter(v, INF)
    if k < 0.60:
        return math.nextafter(v, -INF)
    if k < 0.75:
        return v + r.choice((-1, 1)) * r.choice((0.01, 0.05, 0.1, 0.2, 0.25, 0.5, 1.0))
    if k < 0.90:
        return v + r.uniform(-3, 3)
    return round(v + r.uniform(-20, 20), r.choice((0, 1, 2)))


def pick(r, lo, hi):
    """A setting or a reading: a whole number, a tenth, a rounding tie, or any float."""
    v = r.uniform(lo, hi)
    k = r.random()
    if k < 0.35:
        return float(round(v))
    if k < 0.60:
        return round(v, 1)
    if k < 0.75:
        return math.floor(v) + r.choice((0.05, 0.15, 0.25, 0.35, 0.45, 0.5, 0.55, 0.75, 0.95))
    return v


def odd(r, v, chance=0.01, options=(NAN, INF, -INF, 0.0, -1.0)):
    return r.choice(options) if r.random() < chance else v


# ---------------------------------------------------------------- decide and what reads the same zone
BASE_P = {
    "p1_target": 65.0, "p2_threshold": 60.0, "p2_shot_size": 5.0, "p1_initial": 2.0, "p1_incr": 0.5,
    "p1_max_shots": 6, "p1_time_between_min": 15.0, "dryback_target": 35.0, "p0_max_wait_min": 120.0,
    "ec_target_p0": 3.0, "ec_target_p1": 3.0, "ec_target_p2": 3.2, "p3_emergency_floor": 40.0,
    "p3_emergency_shot": 2.0, "max_daily_volume": 20.0, "field_capacity": 70.0, "max_ec": 9.0, "stacking_on": False,
}  # fmt: skip
BASE_S = {
    "vwc": 55.0, "ec": 3.5, "phase": "P2", "peak_vwc": 65.0, "dryback_pct": 15.0, "dryback_rate": 1.2, "shot_count": 3,
    "phase_minutes": 60.0, "minutes_since_shot": 30.0, "daily_vol": 4.0, "ec_smooth": 3.5, "lights_on": True,
    "lights_just_on": False, "hours_to_lights_on": 18.0, "hours_to_lights_off": 6.0, "uptime_min": 120.0,
}  # fmt: skip


def as_dict(x):
    return {f.name: getattr(x, f.name) for f in dataclasses.fields(x)}


FULL_P, FULL_S = as_dict(core.ZoneParams(**BASE_P)), as_dict(core.ZoneSnapshot(**BASE_S))


def differs(full, x):
    return {k: v for k, v in as_dict(x).items() if v is not full[k] and (v != full[k] or type(v) is not type(full[k]))}


def zone_params(r, wild=False):
    p = dict(FULL_P)
    fc = pick(r, 45, 90)
    p1 = r.choice((fc, fc - pick(r, 0, 12), fc + pick(r, 0, 5)))
    p2 = p1 - pick(r, 1, 15)
    p.update(
        field_capacity=fc, p1_target=p1, p2_threshold=p2, p3_emergency_floor=max(10.0, p2 - pick(r, 1, 30)),
        p2_shot_size=pick(r, 0.5, 10), p1_initial=pick(r, 0.5, 8), p1_incr=r.choice((0.0, 0.5, pick(r, 0, 2))),
        p1_max_shots=r.randint(1, 12), p1_time_between_min=pick(r, 1, 40), dryback_target=pick(r, 2, 60),
        p0_max_wait_min=pick(r, 5, 240), ec_target_p0=pick(r, 0.5, 6), ec_target_p1=pick(r, 0.5, 6),
        ec_target_p2=pick(r, 0.5, 6), p3_emergency_shot=pick(r, 0.5, 8), max_daily_volume=pick(r, 10, 60),
        max_ec=pick(r, 3, 12), stacking_on=r.random() < 0.3,
    )  # fmt: skip
    maybe = {
        "watchdog_hours": lambda: r.choice((0.0, pick(r, 0, 12))),
        "p2_min_interval_min": lambda: pick(r, 1, 120),
        "min_daily_volume": lambda: pick(r, 0, p["max_daily_volume"]),
        "p1_min_shots": lambda: r.randint(0, 8),
        "drown_ceiling": lambda: pick(r, 50, 100),
        "min_floor_finish_h": lambda: pick(r, 0, 12),
        "p3_time_between_min": lambda: r.choice((None, 0.0, pick(r, 0, 60))),
        "p1_rise_pts": lambda: pick(r, 0.1, 5),
        "p1_max_extra_shots": lambda: r.randint(1, 6),
        "p1_stall_shots": lambda: r.randint(0, 4),
        "p1_stall_band": lambda: r.choice((0.0, -1.0, NAN, pick(r, 0, 5))),
        "p0_additional_dryback": lambda: r.choice((0.0, pick(r, 0, 40))),
        "p2_time_between_min": lambda: r.choice((0.0, pick(r, 0, 60))),
        "p3_hold": lambda: True,
        "p3_dryback_target": lambda: r.choice((None, 0.0, pick(r, 0, 60))),
        "p0_min_wait_min": lambda: pick(r, 0, 120),
        "p0_stall_exit": lambda: True,
        "ec_flush_target": lambda: pick(r, 0, 9),
        "p2_dilute_ratio": lambda: pick(r, 1, 3),
        "p2_mode": lambda: r.choice(("timed", "timed_guarded", "moisture")),
        "p2_timed_interval_min": lambda: pick(r, 5, 240),
        "p2_timed_shot_size": lambda: pick(r, 0, 20),
        "p2_timed_first_h": lambda: pick(r, 0, 12),
        "p2_end_h_before_off": lambda: pick(r, 0, 12),
    }
    for key, make in maybe.items():
        if r.random() < 0.35:
            p[key] = make()
    if r.random() < 0.3:
        prof = defaults.SUBSTRATE_PROFILES[r.choice(("generic", "rockwool", "coco"))]
        for key in ("ec_settle_min", "p1_rise_pts", "p0_ec_flush_ratio", "p0_ec_flush_shot", "ec_adjust_up", "ec_adjust_down"):
            p[key] = prof[key]
    if r.random() < 0.05:
        p["ec_adjust_up"] = tuple((pick(r, 1, 3), pick(r, 1, 3)) for _ in range(r.randint(0, 3)))
        p["ec_adjust_down"] = tuple((pick(r, 0, 1), pick(r, 0, 1)) for _ in range(r.randint(0, 3)))
    if wild:  # a setting no one validated: whatever it is, both must say the same
        for key in r.sample(sorted(p), 2):
            if isinstance(p[key], float):
                p[key] = r.choice((0.0, -1.0, 1e6, NAN, INF, -INF))
    return core.ZoneParams(**p)


def zone_snapshot(r, p, wild=False):
    s = dict(FULL_S)
    phase = r.choice(core.PHASES)
    day = r.random() < (0.85 if phase != "P3" else 0.4)
    peak = near(r, p.p1_target, p.field_capacity, p.p2_threshold)
    ceiling = min(p.p1_target, p.field_capacity)
    over = 1.0 - core.p3_dryback(p) / 100.0
    vwc = near(
        r, p.p2_threshold, ceiling, p.p3_emergency_floor, p.field_capacity - 2.0, p.drown_ceiling, peak, peak * over,
        peak * (1.0 - core.p0_dryback(p) / 100.0), core.p2_timed_ceiling(p),
    )  # fmt: skip
    feed = r.choice((None, 3.0, pick(r, 0.5, 4), NAN))
    marks = [
        p.max_ec, p.max_ec - 1.0, p.ec_target_p0 * p.p0_ec_flush_ratio, p.ec_target_p2 * p.p2_dilute_ratio,
        p.ec_target_p1, p.ec_target_p2, 3.0, max(p.ec_flush_target, 0.2),
    ]  # fmt: skip
    marks += [p.ec_target_p1 * k for k, _ in p.ec_adjust_up] + [p.ec_target_p2 * k for k, _ in p.ec_adjust_down]
    ec = r.choice((near(r, *marks), near(r, *marks), near(r, *marks), None, NAN))
    waits = [
        p.p1_time_between_min, p.p2_min_interval_min, p.ec_settle_min, p.p2_time_between_min, p.p3_time_between_min or 0.0,
        p.p2_timed_interval_min, p.watchdog_hours * 60.0, 0.0, 600.0,
    ]  # fmt: skip
    since_on = r.choice((None, near(r, p.p2_timed_first_h, 0.0, 6.0), pick(r, 0, 24)))
    to_off = near(r, p.p2_end_h_before_off, 3.0, p.min_floor_finish_h, 6.0)
    vol = [0.0, p.max_daily_volume, p.min_daily_volume, 4.0]
    settled = r.choice((None, near(r, vwc, ceiling)))
    s.update(
        phase=phase, vwc=vwc, ec=ec, peak_vwc=odd(r, peak, 0.05, (0.0, -1.0)),
        dryback_pct=near(r, core.p0_dryback(p), 0.0, 15.0),
        dryback_rate=r.choice((near(r, core.P0_STALL_RATE_FLOOR), near(r, 0.0, 1.0), pick(r, 0, 5))),
        shot_count=r.choice((0, p.p1_min_shots, p.p1_max_shots, max(0, p.p1_max_shots - 1), r.randint(0, 14))),
        phase_minutes=max(0.0, near(r, p.p0_max_wait_min, p.p0_min_wait_min, core.P0_STALL_AFTER_MIN, 60.0)),
        minutes_since_shot=max(0.0, near(r, *waits)), ec_smooth=ec, lights_on=day,
        lights_just_on=r.random() < (0.15 if day else 0.01),
        hours_to_lights_on=near(r, 1.0, 8.0, 12.0), hours_to_lights_off=to_off, uptime_min=near(r, 10.0, 120.0),
        feed_ec=feed if ec is None or r.random() < 0.8 else near(r, ec), new_grow_day=r.random() < 0.06,
        ec_settled=r.choice((None, near(r, *marks), odd(r, near(r, *marks), 0.1, (NAN, INF)))),
        steering_held=r.random() < 0.12, hours_since_lights_on=since_on, backed_up=r.random() < 0.1,
        p1_reached=r.random() < 0.4, p1_peak_before_shot=r.choice((None, near(r, peak, peak - p.p1_rise_pts))),
        p1_extra_shots=r.choice((0, 0, 1, p.p1_max_extra_shots, r.randint(0, 5))), vwc_settled=settled,
        p1_settled_before_shot=None if settled is None and r.random() < 0.8 else near(r, vwc, (settled or vwc) - p.p1_rise_pts),
        p1_expected_rise=r.choice((None, None, pick(r, 0, 10), NAN, 0.0)),
        p1_flat_shots=r.choice((0, max(0, p.p1_stall_shots - 1), r.randint(0, 4))),
        p1_probe_suspect=r.random() < 0.08, ec_flushing=r.random() < 0.3,
    )  # fmt: skip
    if r.random() < 0.04:  # the overnight dryback needs exactly, or nearly, the 12 hours P2 hands over at
        rate = r.choice((0.25, 0.5, 1.0, 1.5))
        p.dryback_target, p.p3_dryback_target, p.p2_end_h_before_off, p.p3_emergency_floor = 50.0, None, 0.0, 30.0
        s.update(phase="P2", lights_on=True, peak_vwc=80.0, dryback_rate=rate, vwc=near(r, 40.0 + 12.0 * rate),
                 hours_to_lights_on=near(r, 11.5, 12.0), hours_to_lights_off=2.0, new_grow_day=False)  # fmt: skip
    snap = core.ZoneSnapshot(**s)
    if r.random() < 0.05:  # a flush episode at its goal
        snap.phase, snap.ec_flushing, snap.lights_on, snap.new_grow_day = "P2", True, True, False
        p.ec_flush_target, p.p2_dilute_ratio, p.p2_end_h_before_off = pick(r, 0.5, 6), 3.0, 0.0
        snap.feed_ec = r.choice((None, 1.0, 3.0))
        snap.ec_settled, snap.minutes_since_shot = near(r, core.ec_flush_goal(snap, p)), 200.0
    if r.random() < 0.6:
        vol.append(p.min_daily_volume * core.floor_share(snap, p))
    snap.daily_vol = max(0.0, near(r, *vol))
    if wild:
        for key in r.sample(sorted(s), 2):
            if isinstance(getattr(snap, key), float):
                setattr(snap, key, r.choice((0.0, -1.0, 1e6, NAN, INF, -INF)))
    return snap


def zone_case(r, quota=None):
    p = zone_params(r, r.random() < 0.05)
    s = zone_snapshot(r, p, r.random() < 0.08)
    phase, thr, fire, size, reason = core.decide(s, p)
    key = (s.phase, phase, reason.kind, re.sub(r"[-+.\d]+|nan|inf", "", reason))
    seen[f"zone {s.phase}->{phase} {reason.kind}"] += 1
    if quota is not None:
        if quota[key] <= 0:
            return False
        quota[key] -= 1
    rise, need = core.p1_rise(s, p)
    line(
        f="zone", p=differs(FULL_P, p), s=differs(FULL_S, s),
        d=[phase, thr, fire, size, str(reason), reason.kind, reason.cap_exempt], n=core.next_shot_size(s, p),
        w=[{k: v for k, v in i.items() if v is not None} for i in core.waiting_for(s, p)],
        m=[rise, need, core.p1_stall(s, p), core.p0_stalled(s, p), core.floor_share(s, p), core.ec_flush_goal(s, p),
           core.p3_hold_level(s, p)],
    )  # fmt: skip
    return True


# ---------------------------------------------------------------- one generator a function: (inputs, answer[, exception])
def g_params(r):
    p = zone_params(r)
    for key in r.sample(sorted(core._PARAM_BOUNDS), r.randint(0, 6)):
        lo, hi = core._PARAM_BOUNDS[key]
        whole = isinstance(FULL_P[key], int)
        setattr(p, key, max(0, int(near(r, lo, hi))) if whole else odd(r, near(r, lo, hi), 0.15, (NAN, INF, -INF, 1e9, -1e-9)))
    p.p1_min_shots = r.choice((0, p.p1_max_shots, p.p1_max_shots + 1, r.randint(0, 50)))
    if r.random() < 0.2:
        p.min_daily_volume = near(r, p.max_daily_volume)
    if r.random() < 0.2:
        p.p0_min_wait_min = near(r, p.p0_max_wait_min)
    out, warns = core.validate_params(p)
    return {"p": differs(FULL_P, p)}, [differs(as_dict(p), out), warns]


def g_ec_pid(r):
    target, base = pick(r, 0.5, 9), pick(r, 0, 90)
    a = [near(r, target), target, base, r.choice((0.0, r.uniform(-60, 60))), r.choice((0.0, r.uniform(-4, 4)))]
    gains = [r.choice((0.0, pick(r, 0, 5))), r.choice((0.0, 0.05, pick(r, 0, 1), -0.1)), r.choice((0.0, pick(r, 0, 2)))]
    clamp = r.choice((0.2, 0.2, 0.0, pick(r, 0, 1)))
    a = [odd(r, v, 0.01, (NAN, INF, -INF)) for v in a]
    return [*a, gains, clamp], core.ec_pid(*a, gains, clamp)


def g_ec_adjust(r):
    prof = zone_params(r)
    target = odd(r, pick(r, 0.5, 9), 0.05, (0.0, -1.0))
    ec = r.choice((None, NAN, near(r, *[target * k for k, _ in (*core.EC_ADJUST_UP, *core.EC_ADJUST_DOWN)])))
    a = [pick(r, 0, 20), ec, target, prof.ec_adjust_up, prof.ec_adjust_down]
    return a, core.ec_adjust(*a)


def g_settled(r):
    v = [r.choice((pick(r, 20, 80), pick(r, 20, 80), pick(r, 20, 80), None, NAN, INF)) for _ in range(r.randint(0, 12))]
    return v, core.settled_reading(v)


def g_stall_rewater(r):
    at = pick(r, 0, 80)
    a = [at, near(r, at, at - 1.5, 60.0), r.choice((None, NAN, INF, 0.0, -1.0, pick(r, 0, 90)))]
    return a, core.p1_stall_rewater(*a)


def g_vmax(r):
    v, x = [], pick(r, 20, 60)
    delta = r.choice((0.6, 0.6, pick(r, 0, 2)))
    for _ in range(r.randint(0, 14)):
        v.append(round(x, 2) if r.random() < 0.7 else x)
        x += r.choice((near(r, delta), pick(r, 0, 6), r.uniform(-1, 1)))
    if r.random() < 0.1 and v:
        v[r.randrange(len(v))] = None
    a = [r.choice((4, 4, r.randint(1, 8))), delta, r.choice((2, 2, r.randint(1, 4)))]
    if r.random() < 0.03 and v:
        v[r.randrange(len(v))] = NAN
        return [v, *a], core.detect_vmax([x for x in v if x is None or math.isfinite(x)], *a), "vmax-nan"
    return [v, *a], core.detect_vmax(v, *a)


def g_sibling(r):
    want = pick(r, 20, 80)
    zones = [(z, near(r, want, want - 5, want + 5)) for z in r.sample(range(1, 20), r.randint(0, 6))]
    return [want, zones], core.pick_sibling(want, zones)


def g_grace(r):
    now, grace = r.uniform(1.7e9, 1.8e9), r.choice((0.0, pick(r, 0, 240)))
    a = [now, r.choice((None, now - near(r, grace * 60), now + 5, NAN)), grace]
    return a, core.feed_grace_ok(*a)


def g_outliers(r):
    mid = near(r, 5.0, pick(r, 0, 40))
    zones = [[z, r.choice((near(r, mid), near(r, 0.4 * mid), pick(r, 0, 40)))] for z in r.sample(range(1, 20), r.randint(0, 7))]
    return zones, core.cross_zone_outliers({z: types.SimpleNamespace(daily_vol=v) for z, v in zones})


LABELS = ("safe", *core._SYS_UNSAFE, *core._SYS_WARN)


def g_safety(r):
    fc, me = odd(r, pick(r, 40, 100), 0.03, (0.0,)), odd(r, pick(r, 3, 15), 0.03, (0.0,))
    vwc = r.choice((None, NAN, *[near(r, fc, fc - 1.0, fc - 5, fc - 6.0) for _ in range(6)]))
    ec = r.choice((None, NAN, INF, *[near(r, me, me - 0.2, me - 1, me - 1.2) for _ in range(6)]))
    a = [vwc, ec, fc, me, r.choice((None, *LABELS)), r.choice((None, near(r, 5.0), 0.0))]
    return a, core.zone_safety_status(*a)


def g_system(r):
    a = [r.choice(LABELS if r.random() < 0.6 else ("safe", "ec_unknown")) for _ in range(r.randint(0, 8))]
    return a, core.system_safety_status(a)


def g_label(r):
    reason = core.Reason(r.choice(("", "P2 top-up VWC 50<55", "BLOCK daily-cap 20/20L", "x | BLOCK high EC 9.0")), r.choice(tuple(core.CAP_EXEMPT)))
    blocked = r.choice((None, None, "", "feed EC out of band", "żółć ☂ " * r.randint(1, 20)))
    a = [r.choice(core.PHASES), r.random() < 0.5, blocked, r.random() < 0.1]
    return [*a, str(reason), reason.kind], core.zone_status_label(*a, reason)


def g_litres(r):
    unit = r.choice((None, "", "L", "l", "m³", "gal", "m3", " L", "mL", "GAL", "ft³"))
    v = odd(r, pick(r, 0, 500), 0.05, (NAN, INF, 0.0, -1.0))
    if not math.isfinite(v):
        return [v, unit], None, "flow-not-finite"
    return [v, unit], flow.to_litres(v, unit)


def g_reconcile(r):
    want = odd(r, pick(r, 0, 50), 0.1, (0.0, -1.0, 5e-324, NAN, INF))
    got = r.choice((None, near(r, want, want * 0.8, want * 1.2, want * (0.8 - 1e-9), want * (1.2 + 1e-9)), pick(r, 0, 60), NAN))
    if not math.isfinite(want) or (got is not None and not math.isfinite(got)):
        return [want, got], {"ratio": None, "verdict": "unmetered"}, "flow-not-finite"
    return [want, got], flow.reconcile(want, got)


def g_demand(r):
    a = [r.randint(0, 500), r.randint(0, 6), pick(r, 0, 8)]
    return a, guards.zone_demand_lph(*a)


def g_capacity(r):
    run = [r.choice((0.1, 0.2, 0.3, pick(r, 0, 400))) for _ in range(r.randint(0, 5))]
    this = pick(r, 0, 400)
    a = [run, this, r.choice((None, near(r, sum(run) + this), sum(run) + this, 0.0)), r.choice((0, len(run), len(run) + 1, 9))]
    return a, guards.capacity_ok(*a)


def g_worst(r):
    ids = r.sample(range(1, 30), r.randint(0, 9))
    zones = {z: r.choice((0.1, 0.2, 0.3, 48.0, pick(r, 0, 400), 1e16)) for z in ids}
    groups = {z: r.choice((None, "a", "b", "c")) for z in ids if r.random() < 0.8}
    n = r.randint(0, 10)
    return [list(zones.items()), list(groups.items()), n], guards.worst_case_lph(zones, groups, n)


def g_order(r):
    rows = [{"id": i, "priority": r.choice(tuple(guards.PRIORITY)), "requested_at": r.randint(0, 6)} for i in range(r.randint(0, 9))]
    return [[x["priority"], x["requested_at"]] for x in rows], [x["id"] for x in guards.order(rows)]


def g_raw_seconds(r):
    a = [odd(r, pick(r, 0, 20), 0.03), odd(r, pick(r, 0.1, 900), 0.03), odd(r, r.choice((pick(r, 0.001, 2), r.uniform(0.0001, 0.2))), 0.03)]
    if not all(math.isfinite(v) and v > 0 for v in a):
        return a, None, "no-size-no-seconds"
    return a, shot_length.raw_seconds(*a)


def g_cap(r):
    v = r.choice((None, NAN, INF, -INF, near(r, 5.0), near(r, 900.0), pick(r, 0, 4000)))
    return v, shot_length.valid_cap(v)


def g_seconds(r):
    cap = max(5.0, near(r, 5.0, 900.0, 60.0))
    raw = r.choice((near(r, cap), near(r, 5.0), pick(r, 0, 2000), 0.0, -3.0, 1e30))
    return [raw, cap], shot_length.shot_seconds(raw, cap)


UNIT_TEXT = sorted({u for t in defaults.UNITS.values() for u in (*t["convert"], *t["refused"])})


def g_units(r):
    q = r.choice(tuple(defaults.UNITS))
    table = defaults.UNITS[q]
    unit = r.choice((None, "", r.choice(UNIT_TEXT), *[r.choice([*table["convert"], *table["refused"], ""]) for _ in range(4)], "zz", "MW", "°C", "°F", "c", "F"))
    if unit and r.random() < 0.3:
        unit = r.choice((unit.upper(), unit.lower(), f" {unit} ", " ".join(unit), unit.title()))
    lo, hi = table["plausible"]
    v = r.choice((near(r, lo, hi), pick(r, lo, hi), pick(r, 0, 5)))
    key = "".join(str(unit or "").split()).lower()
    if q == "temperature" and key in ("c", "f"):
        return [q, v, unit], defaults.to_canonical(q, v, "°" + key), "bare-c-f"
    if r.random() < 0.02:
        v = r.choice((NAN, INF, -INF))
        out = defaults.to_canonical(q, v, unit)
        return [q, v, unit], (None, "refused" if out[1] == "refused" else "implausible"), "unit-not-finite"
    return [q, v, unit], defaults.to_canonical(q, v, unit)


# ---------------------------------------------------------------- the clock
ZONES = ("UTC", "Pacific/Auckland", "Pacific/Auckland", "America/New_York", "Europe/London", "Australia/Lord_Howe", "America/St_Johns", "Asia/Kolkata", "America/Los_Angeles")
EPOCH = datetime(1970, 1, 1, tzinfo=timezone.utc)


def micros(at):
    return (at - EPOCH) // timedelta(microseconds=1)


def changes(tz, cache={}):
    """The UTC instants, to the minute, at which `tz` changes its offset in 2024-2027."""
    if tz.key not in cache:
        out, t = [], datetime(2024, 1, 1, tzinfo=timezone.utc)
        while t.year < 2028:
            n = t + timedelta(days=1)
            if t.astimezone(tz).utcoffset() != n.astimezone(tz).utcoffset():
                lo, hi = t, n
                while hi - lo > timedelta(minutes=1):
                    mid = lo + (hi - lo) / 2
                    lo, hi = (mid, hi) if mid.astimezone(tz).utcoffset() == t.astimezone(tz).utcoffset() else (lo, mid)
                out.append(hi.replace(second=0, microsecond=0))
            t = n
        cache[tz.key] = out
    return cache[tz.key]


def instant(r, tz, spread_h=30.0):
    """A UTC time in 2024-2027, half of them close to a daylight-saving change."""
    if changes(tz) and r.random() < 0.5:
        base = r.choice(changes(tz)) + timedelta(hours=r.uniform(-spread_h, spread_h))
    else:
        base = datetime(2024, 1, 1, tzinfo=timezone.utc) + timedelta(minutes=r.randint(0, 4 * 365 * 1440))
    k = r.random()
    return base.replace(second=0, microsecond=0) if k < 0.6 else base.replace(microsecond=r.choice((0, 1, 999999)))


def hour(r):
    return r.choice((float(r.randint(0, 23)), 10.0, 22.0, r.randint(0, 95) / 4.0, r.randint(0, 1439) / 60.0, 23.99, 0.0))


def g_photo(r):
    tz = ZoneInfo(r.choice(ZONES))
    on, off = (odd(r, hour(r), 0.02, (24.0, NAN, -1.0, 25.0, INF)) for _ in range(2))
    at = instant(r, tz)
    turn = r.choice((on, off))
    if r.random() < 0.5 and 0 <= turn < 24:  # on the minute the lights change, or the one before
        local = at.astimezone(tz)
        local = local.replace(hour=int(turn), minute=min(59, int(round((turn % 1) * 60))), second=r.choice((0, 59)))
        at = local.astimezone(timezone.utc) - timedelta(minutes=r.choice((0, 0, 1)))
    now = at.astimezone(tz).replace(tzinfo=None, fold=0)
    key = now.date()
    last = r.choice((None, key, key - timedelta(days=1), key - timedelta(days=2), key - timedelta(days=30), key + timedelta(days=1)))
    phase, prev = r.choice(core.PHASES), r.choice((None, True, False))
    a = [micros(at), tz.key, on, off, prev, None if last is None else last.isoformat(), phase]
    if live.usable_lights(on, off) is None:
        return a, None, "unusable-lights"
    room = types.SimpleNamespace(lights_on_hour=on, lights_off_hour=off)
    me = types.SimpleNamespace(_grow_day_start=lambda rm, t: live._grow_day_start(None, rm, t))
    lit = live._lights_on(None, room, now)
    to_on = live._hours_to(None, now, on)
    out = [lit, lit and prev is False, (24.0 - to_on) % 24.0, live._hours_to(None, now, off), to_on,
           live._grow_day_start(None, room, now).isoformat(),
           live._new_grow_day(me, room, {"last_daily_reset": last, "phase": phase}, now, lit)]  # fmt: skip
    return a, out


# ---------------------------------------------------------------- timers
def clock_text(r):
    ok = f"{r.randint(0, 23):02d}:{r.choice((0, 0, 30, r.randint(0, 59))):02d}"
    if r.random() < 0.92:
        return ok
    return r.choice(("24:00", "7:5", "", "12", "12:60", "-1:00", "a:b", "12:00:00", " 6 : 30 ", "1_2:00", "+6:07", "it's", "6:3\\0", "0_:1", "__1:0", "12:"))


def program(r):
    kind = r.choice(("recycle", "simple", "recycle", "simple", "one_off"))
    w = {"kind": r.choice(timers.KINDS)}
    if w["kind"] == "custom":
        w.update({"from": clock_text(r), "to": clock_text(r)})
        if r.random() < 0.05:
            w["to"] = w["from"]
    p = {
        "id": f"p{r.randint(1, 9)}", "type": kind, "zones": [r.randint(1, 4) for _ in range(r.randint(0 if r.random() < 0.1 else 1, 4))],
        "duration_s": odd(r, pick(r, 1, 600), 0.05), "active": r.random() < 0.95, "window": w,
        "sync_time": clock_text(r) if r.random() < 0.5 else None,
        "interval_min": r.choice((None, NAN, 0.5, INF)) if r.random() < 0.05 else near(r, 1.0) if r.random() < 0.05 else r.choice((7.0, 30.0, 60.0, 97.3, pick(r, 10, 400))),
        "frequency_per_day": r.choice((None, 0)) if r.random() < 0.05 else r.randint(1, 30),
        "start_at": None,
    }  # fmt: skip
    return p


def g_validate(r):
    p = program(r)
    if p["type"] == "one_off" and r.random() < 0.8:
        p["start_at"] = "2025-04-06T01:30:00+00:00"
    lights = r.choice((None, (hour(r), hour(r))))
    try:
        return [p, lights], {"zones": timers.validate(p, lights)["zones"]}
    except ValueError as e:
        return [p, lights], {"error": str(e)}


def g_project(r):
    p, tz = program(r), ZoneInfo(r.choice(ZONES))
    if p["interval_min"] is not None and p["interval_min"] < 7:
        p["interval_min"] = 7.0
    start = instant(r, tz, r.choice((1.0, 40.0)))
    end = start + timedelta(minutes=r.choice((1, 30, 120, 1440, 1440, 2880, r.randint(1, 3000))))
    lights = (hour(r), hour(r))
    if p["type"] == "one_off":
        p["start_at"] = r.choice((start, end, start + (end - start) / 2, end - timedelta(microseconds=1))).isoformat()
    a = [p, lights, tz.key, micros(start), micros(end)]
    slots = lambda s, e: [[micros(i.at.astimezone(timezone.utc)), i.zone] for i in timers.project(p, lights, s.astimezone(tz), e)]  # noqa: E731
    twice = lambda t: (n := t.astimezone(tz).replace(fold=0)).utcoffset() != n.replace(fold=1).utcoffset()  # noqa: E731
    try:
        if twice(start) or twice(end):
            # The reference compares wall times, so a range that begins or ends in the repeated hour
            # gives a slot twice or not at all. By instants each slot belongs to exactly one range.
            day = timedelta(days=1)
            rows = [x for x in slots(start - day, end + day) if micros(start) <= x[0] < micros(end)]
            return a, rows, "repeated-hour"
        return a, slots(start, end)
    except ValueError as e:
        return a, {"error": str(e)}


# ---------------------------------------------------------------- probes
def g_fuse(r):
    n = r.choice((0, 1, 2, 2, 3, 3, 4, 5, 6))
    vwc = r.random() < 0.5
    lo, hi = (0.0, 100.0) if vwc else (0.0, 20.0)
    far = const.PROBE_FAR["vwc" if vwc else "ec"] if r.random() < 0.9 else None
    mid = pick(r, 0.1 * hi, 0.7 * hi)
    limit = max(15.0 if vwc else 1.0, 0.4 * mid)
    rows = []
    for i in range(n):
        v = r.choice((near(r, mid) if vwc else mid + r.uniform(-0.4, 0.4), mid, near(r, mid + limit, mid - limit), pick(r, lo, hi)))
        v = odd(r, v, 0.2, (None, NAN, lo, hi, math.nextafter(hi, INF), -0.1))
        rows.append((f"sensor.p{i if r.random() < 0.97 else 0}", v, r.choice((None, 5.0, 60.0, near(r, 1200.0), near(r, 1200.0), 9000.0))))
    ids = [x[0] for x in rows]
    offsets = {i: r.choice((0.0, r.uniform(-8, 8))) for i in (ids if r.random() < 0.8 else ids[1:] + ["sensor.gone"])} if r.random() < 0.7 else {}
    kinds = {i: r.choice(("pore", "bulk", "unknown")) for i in ids} if not vwc and r.random() < 0.6 else {}
    method = r.choice(const.PROBE_METHODS)
    before = dict(offsets)
    value, d = calculations.fuse_probes(rows, offsets, lo, hi, const.PROBE_STALE_SECONDS, method, far, kinds)
    quality = {k: [q["quality"], q["reason"]] for k, q in d["quality"].items()}
    out = [value, d["probes"], d["used"], d["excluded"], d["spread"], d["steered_by"], d.get("ec_type"), quality, offsets]
    return [rows, before, lo, hi, const.PROBE_STALE_SECONDS, method, far, kinds], out


def g_reading(r):
    q = r.choice(("vwc", "vwc", "ec"))
    lo, hi = defaults.UNITS[q]["plausible"]
    v = r.choice((None, NAN, near(r, lo, hi), pick(r, lo, hi), pick(r, lo, hi)))
    if v is not None and v != v:
        v = None  # the reference's _device already reads a value that is not a number as none
    Clock.at = datetime(2025, 6, 1, 12, tzinfo=timezone.utc)
    age = r.choice((None, near(r, 1200.0), near(r, 1200.0), near(r, -60.0), pick(r, 0, 4000)))
    if age is not None:
        age = round(age, 6)
    changed = None if age is None else (Clock.at - timedelta(seconds=age)).isoformat()
    age = None if age is None else (Clock.at - datetime.fromisoformat(changed)).total_seconds()
    raw = None if v is None else repr(v)
    me = types.SimpleNamespace(_device=lambda *a: (v, raw, "%", changed, "recognised", {}))
    got = live._read_sensor(me, "sensor.demo", q)
    code = None
    if got is None:
        env = live._unreadable.__globals__
        table = env["UNITS"]
        env["UNITS"] = {**table, "vwc": table[q]}
        code = live._unreadable(me, "sensor.demo")[0]
        env["UNITS"] = table
    return [v, age, lo, hi], [got, code]


# ---------------------------------------------------------------- the sump water balance
def g_runoff(r):
    """A pit filled by feed, units and seepage, its pump, and every step the controller takes on it."""
    t0 = 1.75e9 + r.randint(0, 10**6)
    days = r.choice((1, 3, 5, 8))
    units = [f"switch.demo_ac{i}" for i in range(r.randint(0, 3))]
    st = runoff.fresh()
    end = t0 + days * 86400
    on = {u: [] for u in units}
    for u in units:
        t = t0
        while t < end:
            t += r.uniform(600, 14000)
            stop = t + r.uniform(300, 9000)
            on[u].append([round(t, 1), round(stop, 1)])
            t = stop
    places = r.choice((0, 1))  # whole seconds land on the limits exactly, tenths beside them
    shots, t = [], t0
    dry = r.random() < 0.1  # nothing fed and, below, a substrate that does not change: a balance of 0
    while t < end and not dry:
        t += r.uniform(1200, 9000)
        shots.append([round(t), r.choice((pick(r, 1, 30), 0.0))])
    shots += [[t0 + d * 86400, 5.0] for d in range(days + 1) if not dry and r.random() < 0.3]
    inflow = [r.uniform(0, 0.8) for _ in units]
    runs, t = [], t0
    gap = r.uniform(1500, 9000)
    even = r.random() < 0.05  # a pit that fills at one rate: nothing for a fit to explain
    while t < end:
        t += 3600.0 if even else gap * r.uniform(0.5, 1.5) / (1.0 + sum(k for k, u in zip(inflow, units) if any(a <= t < b for a, b in on[u])))
        length = r.choice((60, 90, 1800, 1801, 3600)) if r.random() < 0.02 and not even else 60 if even else r.uniform(30, 200)
        start = round(t, places)
        runs.append([start, round(start + length, places)])
        if r.random() < 0.02 and not even:
            t = start + r.choice((21600, 21600 + length, 30000)) - (gap if r.random() < 0.5 else 0)
            runs.append([start + 21600, start + 21660])
            t = start + 21660
    for d in range(days + 1):  # a run that starts, or a stuck one that ends, as the grow-day turns
        if r.random() < 0.2:
            mark = t0 + d * 86400
            runs.append(r.choice(([mark, mark + 60], [mark, mark + 2000], [mark - 2000, mark])))
    runs.sort()
    cut = r.randint(0, len(runs))
    again = [[a + 5, b + r.choice((0, 30))] for a, b in runs[max(0, cut - 2) : cut]]
    st["runs"] = runoff.merge(runs[:cut], again + runs[cut:])
    ops = {"merge": [runs[:cut], again + runs[cut:], st["runs"]]}
    st["on"] = {u: runoff.merge([], on[u]) for u in units}
    for at, litres in shots:
        runoff.add_shot(st, at, litres)
    ops["shots"], ops["on"], ops["units"] = shots, st["on"], units

    closed = []
    ticks = []
    for d in range(days + 1):
        name = (date(2025, 6, 1) + timedelta(days=d)).isoformat()
        for _ in range(r.randint(1, 2)):
            sub = 90.0 if dry else r.choice((None, pick(r, 50, 200), pick(r, 50, 200), pick(r, 50, 200)))
            ticks.append([name, t0 + d * 86400, sub])
            c = runoff.day_tick(st, *ticks[-1])
            closed.append(None if c is None else dict(c))
    ops["ticks"], ops["closed"] = ticks, closed
    cv = runoff.closure_volume(st)
    ops["volume"] = cv
    most = r.choice((0.0, 5.0, 90.0, 240.0, -1.0, 19.9))
    f = runoff.fit(st, units, most)
    ops["fit"] = [most, f]
    volume = r.choice((None, 0.0, cv, pick(r, 5, 60)))
    now_s, today = end + r.choice((0, 21600, r.randint(0, 40000))), end - r.choice((0, 21600, 50000, 86400))
    edge = r.choice([x[1] for x in (*runs, *(y for v in on.values() for y in v))]) + runoff.KEEP_S
    why = r.choice((None, None, None, "", "the pump has no power reading"))
    state, attrs = runoff.estimate(st, units, volume=volume, volume_source="closure", f=f, now_s=now_s, today_start_s=today, unresolvable=why)
    ops["estimate"] = [volume, now_s, today, why, state, {k: v for k, v in attrs.items() if v is not None}, runoff.words(state, attrs)]
    old = r.choice((edge, now_s + r.choice((0, 7 * 86400, 13 * 86400, 30 * 86400))))
    kept = json.loads(json.dumps(st))
    runoff.prune(kept, old)
    ops["prune"] = [old, len(kept["runs"]), len(kept["shots"]), {k: len(v) for k, v in kept["on"].items()}, runoff.has_data(kept)]
    return ops, None


def g_plug(r):
    """A plug's history as spans, with its dropouts, and a saved book with damage in it."""
    t, rows = 1.75e9, []
    for _ in range(r.randint(0, 14)):
        t += r.choice((near(r, 300.0), pick(r, 1, 900), 300.0))
        rows.append([r.choice((None, 0.0, 5.0, near(r, 20.0), 400.0)), t])
    bridged = runoff.bridge([tuple(x) for x in rows])
    over = lambda v: v is not None and v > 20.0  # noqa: E731
    sp = [runoff.spans(x, over, t + 60) for x in ([tuple(x) for x in rows], bridged)]
    junk = (None, "x", [1], [1, "2"], [True, 3], [1, 2, 3], {}, [t, None], 7)
    pairs = lambda: r.sample([[a, b] for a, b in sp[0]] + [[t, t + 5], [t - 50, t + 1], [t + 5, t + 9]], r.randint(0, 3)) + [r.choice(junk) for _ in range(r.randint(0, 2))]  # noqa: E731
    first = min([a for a, _ in sp[0]], default=t)
    day = {"date": "2025-06-01", "start": r.choice((t - 900, first)), "end": t, "runs": 7, "fed_l": 12.5, "stuck": False}
    saved = {
        "runs": r.choice((pairs(), pairs(), None, [])), "shots": pairs(),
        "on": r.choice((None, 5, {"switch.demo_ac": pairs(), "bad": r.choice((None, 3, []))})),
        "cursor": r.choice((None, t, "x", True, 5)),
        "days": [r.choice((day, {**day, "start": None}, {"date": 5}, 3, {**day, "date": f"2025-05-{i + 1:02d}"})) for i in range(r.randint(0, 17))],
        "day": r.choice((None, {"date": "2025-06-02", "start": t, "substrate_l": 90.0}, {"date": None}, 4)),
    }  # fmt: skip
    if r.random() < 0.05:
        saved = r.choice((None, [], 3, "x", {}))
    got = runoff.load(json.loads(json.dumps(saved)))
    return [rows, t + 60, bridged, sp, saved], got


def g_bounds(r):
    v = [odd(r, r.choice((float(r.randint(0, 400)), pick(r, 0, 60))), 0.05) for _ in range(3)]
    return v, [bounds.daily_volume_bound(v[0], v[1]), bounds.starting_daily_volume(v[0], v[1]), bounds.shot_duration_bound(*v)]


EACH = {
    "validate_params": g_params, "ec_pid": g_ec_pid, "ec_adjust": g_ec_adjust, "settled_reading": g_settled,
    "p1_stall_rewater": g_stall_rewater, "detect_vmax": g_vmax, "pick_sibling": g_sibling, "feed_grace_ok": g_grace,
    "cross_zone_outliers": g_outliers, "zone_safety_status": g_safety, "system_safety_status": g_system,
    "zone_status_label": g_label, "to_litres": g_litres, "reconcile": g_reconcile, "zone_demand_lph": g_demand,
    "capacity_ok": g_capacity, "worst_case_lph": g_worst, "order": g_order, "raw_seconds": g_raw_seconds,
    "valid_cap": g_cap, "shot_seconds": g_seconds, "to_canonical": g_units, "photoperiod": g_photo,
    "timer_validate": g_validate, "timer_project": g_project, "fuse_probes": g_fuse, "usable_reading": g_reading,
    "runoff": g_runoff, "runoff_load": g_plug, "bounds": g_bounds,
}  # fmt: skip


def tables():
    """The tables that are data: every setting default, substrate profile and error code."""
    settings = {**defaults.ENTITY_DEFAULTS, **defaults.CONTROLLER_FALLBACKS}
    line(f="defaults", o={k: [defaults.ENTITY_DEFAULTS.get(k), defaults.CONTROLLER_FALLBACKS.get(k)] for k in settings})
    line(f="profiles", o=defaults.SUBSTRATE_PROFILES)
    codes = json.loads((ROOT / "docs" / "error-codes.json").read_text(encoding="utf-8"))["codes"]
    line(f="codes", o=[[c["code"], c["severity"], c["title"], c["meaning"]] for c in codes])


def main():
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument("--seed", type=int, default=1)
    a.add_argument("--cases", type=int, default=20000, help="cases of each function")
    a.add_argument("--zones", type=int, help="cases of decide and what goes with it (default: --cases)")
    a.add_argument("--only", nargs="*", help="only these functions (zone, or a name below)")
    a.add_argument("--fixture", metavar="FILE", help="write the small set kept in the repository, gzipped, to FILE")
    o = a.parse_args()
    if o.fixture:  # no name and no time in the header, so the same cases give the same file
        packed = gzip.GzipFile(filename="", fileobj=open(o.fixture, "wb"), mode="wb", compresslevel=9, mtime=0)
        sys.stdout = io.TextIOWrapper(packed, encoding="utf-8", newline="\n")
    else:
        sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    line(f="base", p=FULL_P, s=FULL_S)
    tables()
    want = o.only or ["zone", *EACH]
    if "zone" in want:
        r = random.Random(f"{o.seed} zone")
        if o.fixture:  # a few of every way in and out of every phase, however rare
            quota = defaultdict(lambda: 4)
            for _ in range(60000):
                zone_case(r, quota)
        else:
            for _ in range(o.zones or o.cases):
                zone_case(r)
    heavy = {"runoff": 6, "timer_project": 60, "runoff_load": 60, "photoperiod": 200}
    for name in [n for n in EACH if n in want]:
        r = random.Random(f"{o.seed} {name}")
        for _ in range(heavy.get(name, 80) if o.fixture else o.cases):
            i, out, *x = EACH[name](r)
            seen[f"{name} exception {x[0]}" if x else name] += 1
            line(f=name, i=i, o=out, **({"x": x[0]} if x else {}))
    if o.fixture:
        sys.stdout.close()
        packed.fileobj.close()
    for k, n in sorted(seen.items()):
        print(f"{n:9d}  {k}", file=sys.stderr)


if __name__ == "__main__":
    main()
