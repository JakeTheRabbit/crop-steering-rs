"""Run scripted grow-days through the live Python controller and write down what it did.

    TZ=UTC0 python dump_days.py <checkout of the Python project>

For each day in DAYS it writes <name>.json next to this file: the day's script (so the Rust test runs the
same one), the settings the controller used, its phase changes and its shots as the valves really ran.
Nothing real is touched: the controller talks to an in-memory Home Assistant (tests/fake_ha.py) with slabs
that dry and take water up, on a clock that only moves when somebody sleeps.
"""

import dataclasses
import datetime as dt
import json
import os
import pathlib
import sys
import tempfile
import time

HERE = pathlib.Path(__file__).resolve().parent
UTC = dt.timezone.utc
RealDatetime = dt.datetime
START, END = RealDatetime(2026, 6, 1, 5, 30), RealDatetime(2026, 6, 2, 7, 0)
POLL_S = 60

PUMP, MAIN = "switch.demo_pump", "switch.demo_main"
FEED_EC, FEED_PH = "sensor.demo_feed_ec", "sensor.demo_feed_ph"
SETTINGS = {
    "plant_count": 63, "substrate_volume": 8.3, "drippers_per_plant": 2, "dripper_flow_rate": 1.2,
    "p1_target_vwc": 62, "p2_vwc_threshold": 57, "field_capacity": 68, "max_daily_volume": 200,
    "p1_initial_shot_size": 2, "p1_shot_size_increment": 0.5, "p1_maximum_shots": 6, "p1_minimum_shots": 3,
    "p1_time_between_shots": 15, "vegetative_dryback_target": 15, "generative_dryback_target": 15,
    "p0_maximum_wait_time": 120, "p2_shot_size": 3, "p3_emergency_vwc_threshold": 40,
    "p3_emergency_shot_size": 2, "maximum_ec": 9, "watchdog_hours": 3,
    "ec_target_veg_p0": 3, "ec_target_veg_p1": 3, "ec_target_veg_p2": 3.2,
    "ec_target_gen_p0": 3, "ec_target_gen_p1": 3, "ec_target_gen_p2": 3.2,
    "maximum_shot_duration": 900, "lights_on_hour": 6, "lights_off_hour": 18,
    "irrigation_ec_min": 1.0, "irrigation_ec_max": 3.5, "irrigation_ph_min": 5.5, "irrigation_ph_max": 6.5,
}
SLAB = {"ec": 3.0, "full": 66.0, "dry_lit": 1.6, "dry_dark": 0.5, "uptake": 0.9}


def vwc(z):
    return f"sensor.demo_vwc_{z}"


# Each day: its slabs (water by zone, and what differs from SLAB), settings, and what happens when.
DAYS = {
    "normal": {"water": [55.4, 55.8, 56.2]},
    # The slabs hold less than the target, so the ramp stops lifting them.
    "stalled_p1": {"water": [57.0, 57.6], "slab": {"full": 61.2},
                   "settings": {"p1_maximum_shots": 12, "max_daily_volume": 400, "p2_vwc_threshold": 60}},
    "high_ec": {"water": [56.0, 57.0], "slab": {"ec": 8.6}, "settings": {"p2_vwc_threshold": 56}},
    # One probe dies and its zone copies the other; then both are dead.
    "dead_probe": {
        "water": [55.4, 55.8], "settings": {"max_daily_volume": 400},
        "events": [["2026-06-01T08:30:00", vwc(1), "unavailable"], ["2026-06-01T14:30:00", vwc(1), None],
                   ["2026-06-01T15:00:00", vwc(2), "unavailable"], ["2026-06-01T15:00:00", vwc(1), "unavailable"]],
    },
    "feed_out_of_band": {
        "water": [55.4, 55.8],
        "events": [["2026-06-01T08:30:00", FEED_EC, "4.4"], ["2026-06-01T10:00:00", FEED_EC, "2.4"],
                   ["2026-06-01T12:00:00", FEED_PH, "unavailable"], ["2026-06-01T17:00:00", FEED_PH, "5.9"]],
    },
}


class Clock(RealDatetime):
    """The one clock: `datetime` in every module of the controller, which asks for this very type."""

    at = None

    @classmethod
    def now(cls, tz=None):
        return cls.at.replace(tzinfo=UTC).astimezone(tz) if tz else cls.at

    @classmethod
    def utcnow(cls):
        return cls.at


def freeze_time():
    began = Clock.at = Clock.fromisoformat(START.isoformat())
    time.monotonic = lambda: 1000.0 + (Clock.at - began).total_seconds()
    time.time = lambda: Clock.at.replace(tzinfo=UTC).timestamp()

    def sleep(seconds):
        Clock.at += dt.timedelta(seconds=max(0.0, float(seconds)))

    time.sleep = sleep


def patch_modules(root):
    for m in list(sys.modules.values()):
        path = str(getattr(m, "__file__", None) or "")
        if path.startswith(root) and getattr(m, "datetime", None) is RealDatetime:
            m.datetime = Clock


class Room:
    """The slabs, second by second. The Rust test's harness has the same sums."""

    def __init__(self, day):
        self.slabs = {
            z: {**SLAB, **day.get("slab", {}), "water": w, "given": 0.0} for z, w in enumerate(day["water"], 1)
        }
        settings = {**SETTINGS, **day.get("settings", {})}
        self.litres = settings["plant_count"] * settings["substrate_volume"]
        self.flow = settings["plant_count"] * settings["drippers_per_plant"] * settings["dripper_flow_rate"] / 3600
        self.events = [(RealDatetime.fromisoformat(at), e, v) for at, e, v in day.get("events", [])]
        self.cut, self.moved, self.on = set(), START, {}
        self.runs, self.opened = [], {}
        self.feed_ec, self.feed = 2.4, {FEED_EC: "2.4", FEED_PH: "5.9"}

    def fed(self, z):
        return all(self.on.get(e) for e in (f"switch.demo_valve_{z}", PUMP, MAIN))

    def follow(self, fake):
        fed = {z: self.fed(z) for z in self.slabs}
        while self.moved + dt.timedelta(seconds=1) <= Clock.at:
            self.moved += dt.timedelta(seconds=1)
            lit = 6 <= self.moved.hour < 18
            for z, s in self.slabs.items():
                drop = (s["dry_lit"] if lit else s["dry_dark"]) / 3600.0
                s["water"] -= drop
                s["ec"] += drop * 0.06
                if fed[z]:
                    s["given"] += self.flow
                    pct = self.flow / self.litres * 100.0
                    s["water"] += min(pct * s["uptake"], max(s["full"] - s["water"], 0.0))
                    s["ec"] += (self.feed_ec - s["ec"]) * pct / 100.0 * 2.0
            while self.events and self.events[0][0] <= self.moved:
                _, entity, value = self.events.pop(0)
                if value is None:
                    self.cut.discard(entity)
                elif entity in (FEED_EC, FEED_PH):
                    self.feed[entity] = value
                else:
                    self.cut.add(entity)
                    fake.put(entity, value)
        for entity, value in self.feed.items():
            fake.put(entity, value)
        for z, s in self.slabs.items():
            for entity, value in ((vwc(z), f"{s['water']:.2f}"), (f"sensor.demo_ec_{z}", f"{s['ec']:.3f}")):
                if entity not in self.cut:
                    fake.put(entity, value)


def run(root, name, day):
    import controller
    import fake_ha

    Clock.at = Clock.fromisoformat(START.isoformat())
    room = Room(day)

    class Fake(fake_ha.FakeHA):
        def put(self, entity, value):
            self.set_state(entity, value, self.states.get(entity, (None, {}))[1],
                           last_updated=Clock.now(UTC).isoformat())

        def ha_get(self, entity, timeout=8):
            room.follow(self)
            return super().ha_get(entity, timeout)

        def ha_call(self, domain, service, **data):
            room.follow(self)
            if domain == "switch":
                entity, on = data["entity_id"], service == "turn_on"
                if entity.startswith("switch.demo_valve_"):
                    z = int(entity.rsplit("_", 1)[1])
                    if on:
                        room.opened[z] = Clock.at
                    elif z in room.opened:
                        room.runs.append([room.opened.pop(z), z, Clock.at])
                room.on[entity] = on
            return super().ha_call(domain, service, **data)

    fake = Fake()
    zones = list(room.slabs)
    options = {
        "num_zones": len(zones), "enable_flag": "input_boolean.kill",
        "feed_ec_sensor": FEED_EC, "feed_ph_sensor": FEED_PH,
        "hardware": {"pump": PUMP, "mainline": MAIN, "valves": {str(z): f"switch.demo_valve_{z}" for z in zones}},
        "zones": {str(z): {"vwc": vwc(z), "ec": f"sensor.demo_ec_{z}"} for z in zones},
        "lights_on_hour": 6, "lights_off_hour": 18,
    }
    for z in zones:
        for kind, unit in (("vwc", "%"), ("ec", "mS/cm")):
            fake.states[f"sensor.demo_{kind}_{z}"] = ("0", {"unit_of_measurement": unit}, None)
    for entity in ["input_boolean.kill", "switch.crop_steering_system_enabled",
                   "switch.crop_steering_auto_irrigation_enabled",
                   *(f"switch.crop_steering_zone_{z}_enabled" for z in zones)]:
        fake.put(entity, "on")
    for entity in [PUMP, MAIN, *(f"switch.demo_valve_{z}" for z in zones)]:
        fake.put(entity, "off")
    fake.set_state(FEED_EC, "2.4", {"unit_of_measurement": "mS/cm"}, Clock.now(UTC).isoformat())
    fake.set_state(FEED_PH, "5.9", {"unit_of_measurement": "pH"}, Clock.now(UTC).isoformat())
    for key, value in {**SETTINGS, **day.get("settings", {})}.items():
        fake.put(f"number.crop_steering_{key}", str(value))

    with tempfile.TemporaryDirectory() as scratch:
        os.environ["F2_STATE_PATH"] = str(pathlib.Path(scratch) / "state.json")
        os.environ["F2_ALIVE_PATH"] = str(pathlib.Path(scratch) / "alive")
        fake_ha.install(controller, fake, options)
        controller.ha_logbook = lambda entity, since, timeout=8: []
        c = controller.Controller()
        r = c.rooms[0]
        params = {z: dataclasses.asdict(c._params(r, z)) for z in zones}
        phases, shots = {z: [] for z in zones}, []
        was = {z: r.state[z]["phase"] for z in zones}
        while Clock.at < END:
            began, seen = Clock.at, len(room.runs)
            patch_modules(root)
            c.loop_once(Clock.now())
            for z in zones:
                if r.state[z]["phase"] != was[z]:
                    was[z] = r.state[z]["phase"]
                    phases[z].append([began.isoformat(), was[z]])
            for at, z, closed in room.runs[seen:]:
                kind = r.__dict__.get("_last_shot_kind", {}).get(z)
                shots.append([at.isoformat(), z, kind, round((closed - at).total_seconds())])
            Clock.at = max(Clock.at, began + dt.timedelta(seconds=POLL_S))
            room.follow(fake)
    out = {
        "start": START.isoformat(), "end": END.isoformat(), "poll_s": POLL_S,
        "slabs": {z: {**SLAB, **day.get("slab", {}), "water": w} for z, w in enumerate(day["water"], 1)},
        "events": day.get("events", []), "params": params, "phases": phases, "shots": shots,
        "daily_l": {z: round(r.state[z]["daily_vol"], 2) for z in zones},
    }
    (HERE / f"{name}.json").write_text(json.dumps(out, indent=1, default=str) + "\n", encoding="utf-8", newline="\n")
    print(name, {z: [p[1] for p in v] for z, v in phases.items()}, len(shots), "shots")


def main():
    if dt.datetime.now().astimezone().utcoffset():
        sys.exit("run it with TZ=UTC0: the controller reads the machine's local time")
    app = pathlib.Path(sys.argv[1]).resolve() / "addons" / "f2_control"
    sys.path[:0] = [str(app / "f2_control"), str(app / "tests")]
    os.environ.update(F2_RUNTIME="addon", SUPERVISOR_TOKEN="fake")
    os.environ.pop("HA_URL", None)
    scratch = tempfile.mkdtemp()
    os.environ["F2_STATE_PATH"] = os.path.join(scratch, "state.json")
    os.environ["F2_ALIVE_PATH"] = os.path.join(scratch, "alive")
    import controller

    controller._GATE = controller._AuthGate()
    freeze_time()
    patch_modules(str(app))
    names = sys.argv[2:] or list(DAYS)
    for name in names:
        run(str(app), name, DAYS[name])


if __name__ == "__main__":
    main()
